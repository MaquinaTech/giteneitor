import Darwin
import Foundation

/// Runs a subprocess without blocking threads and can always be stopped.
///
/// - The child starts in its own session (`setsid`): it has no controlling terminal, so tools like
///   `ssh` can never wait for a password on a TTY, and the child leads its own process group.
/// - Stopping (cancellation, timeout, output limit) signals the whole group, so hooks and other
///   descendants die with git. `SIGTERM` is escalated to `SIGKILL` after `killGrace`.
/// - Output is read with `DispatchIO`. Once the direct child has exited, the call returns at most
///   `drainGrace` later even if a descendant still holds the pipes open (e.g. a hook that started
///   a background job).
final class ChildProcess: @unchecked Sendable {
    enum Failure: Error, Equatable {
        case timedOut
        case launch(String)
    }

    struct Limits: Sendable {
        /// Maximum total run time.
        var timeout: Duration?
        /// Maximum time without any output on stdout or stderr.
        var idleTimeout: Duration?
        /// Stop reading (and stop the process) once stdout exceeds this many bytes.
        var maxOutputBytes: Int?

        init(timeout: Duration? = nil, idleTimeout: Duration? = nil, maxOutputBytes: Int? = nil) {
            self.timeout = timeout
            self.idleTimeout = idleTimeout
            self.maxOutputBytes = maxOutputBytes
        }
    }

    struct Output: Sendable {
        var exitCode: Int32
        var stdout: Data
        var stderr: Data
        /// `stdout` was cut at `Limits.maxOutputBytes` and the process was stopped.
        var truncated: Bool
    }

    static let killGrace: DispatchTimeInterval = .seconds(2)
    static let drainGrace: DispatchTimeInterval = .seconds(2)

    private enum StopReason { case cancelled, timedOut, outputLimit }

    private let executable: URL
    private let arguments: [String]
    private let directory: URL
    private let environment: [String: String]
    private let input: Data?

    // Everything below is confined to `queue`.
    private let queue = DispatchQueue(label: "giteneitor.process")
    private var continuation: CheckedContinuation<Output, Error>?
    private var limits = Limits()
    private var pid: pid_t = 0
    private var exitStatus: Int32?
    private var stopReason: StopReason?
    private var finished = false
    private var stdout = Data()
    private var stderr = Data()
    private var openReaders = 0
    private var readers: [DispatchIO] = []
    private var writer: DispatchIO?
    private var exitSource: DispatchSourceProcess?
    private var timer: DispatchSourceTimer?
    private var startedAt = ContinuousClock.now
    private var lastActivity = ContinuousClock.now

    init(executable: URL, arguments: [String], directory: URL, environment: [String: String], input: Data?) {
        self.executable = executable
        self.arguments = arguments
        self.directory = directory
        self.environment = environment
        self.input = input
    }

    func run(timeout: Duration? = nil) async throws -> Output {
        try await run(limits: Limits(timeout: timeout))
    }

    func run(limits: Limits) async throws -> Output {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                queue.async { self.start(continuation, limits: limits) }
            }
        } onCancel: {
            queue.async { self.stop(.cancelled) }
        }
    }

    // MARK: - Lifecycle (on `queue`)

    private func start(_ continuation: CheckedContinuation<Output, Error>, limits: Limits) {
        if stopReason == .cancelled {
            finished = true
            continuation.resume(throwing: CancellationError())
            return
        }
        self.continuation = continuation
        self.limits = limits

        let pipes: (stdin: [Int32]?, stdout: [Int32], stderr: [Int32])
        do {
            pipes = (input == nil ? nil : try Self.makePipe(), try Self.makePipe(), try Self.makePipe())
        } catch {
            finish(with: .failure(error))
            return
        }
        do {
            pid = try spawn(stdin: pipes.stdin?[0], stdout: pipes.stdout[1], stderr: pipes.stderr[1])
        } catch {
            for fd in (pipes.stdin ?? []) + pipes.stdout + pipes.stderr { close(fd) }
            finish(with: .failure(error))
            return
        }
        // The child owns its ends now; the parent must close its copies to ever see EOF.
        if let stdinPipe = pipes.stdin { close(stdinPipe[0]) }
        close(pipes.stdout[1])
        close(pipes.stderr[1])

        startedAt = .now
        lastActivity = startedAt
        read(pipes.stdout[0], isStdout: true)
        read(pipes.stderr[0], isStdout: false)
        if let stdinPipe = pipes.stdin, let input { write(input, to: stdinPipe[1]) }
        watchExit()
        startTimer()
    }

    private func stop(_ reason: StopReason) {
        guard !finished else { return }
        if stopReason == nil { stopReason = reason }
        guard pid > 0 else { return }  // `start` will see `stopReason`.
        signalGroup(SIGTERM)
        queue.asyncAfter(deadline: .now() + Self.killGrace) { [self] in
            guard !finished else { return }
            signalGroup(SIGKILL)
            queue.asyncAfter(deadline: .now() + Self.drainGrace) { [self] in abandonReaders() }
        }
    }

    private func signalGroup(_ signal: Int32) {
        guard pid > 0 else { return }
        // The child is a session (and process group) leader, so `-pid` reaches all its descendants
        // that did not detach themselves.
        kill(-pid, signal)
        if exitStatus == nil { kill(pid, signal) }
    }

    private func finish(with result: Result<Output, Error>) {
        guard !finished else { return }
        finished = true
        timer?.cancel()
        timer = nil
        exitSource?.cancel()
        exitSource = nil
        for reader in readers { reader.close(flags: .stop) }
        readers = []
        writer?.close(flags: .stop)
        writer = nil
        continuation?.resume(with: result)
        continuation = nil
    }

    private func finishIfDone() {
        guard !finished, let status = exitStatus, openReaders == 0 else { return }
        switch stopReason {
        case .timedOut: finish(with: .failure(Failure.timedOut))
        case .cancelled: finish(with: .failure(CancellationError()))
        case .outputLimit, nil:
            finish(with: .success(Output(
                exitCode: status, stdout: stdout, stderr: stderr, truncated: stopReason == .outputLimit
            )))
        }
    }

    private func abandonReaders() {
        for reader in readers { reader.close(flags: .stop) }
    }

    // MARK: - I/O (on `queue`)

    private func read(_ fd: Int32, isStdout: Bool) {
        openReaders += 1
        let channel = DispatchIO(type: .stream, fileDescriptor: fd, queue: queue) { _ in close(fd) }
        channel.setLimit(lowWater: 1)
        readers.append(channel)
        channel.read(offset: 0, length: Int.max, queue: queue) { [self] done, data, _ in
            if let data, !data.isEmpty, !finished {
                lastActivity = .now
                if isStdout {
                    // Past the limit the rest of stdout is discarded while the process stops.
                    if stopReason != .outputLimit {
                        Self.append(data, to: &stdout)
                        if let limit = limits.maxOutputBytes, stdout.count > limit {
                            stdout.removeSubrange(limit...)
                            stop(.outputLimit)
                        }
                    }
                } else {
                    Self.append(data, to: &stderr)
                }
            }
            if done {
                openReaders -= 1
                finishIfDone()
            }
        }
    }

    private static func append(_ data: DispatchData, to buffer: inout Data) {
        data.enumerateBytes { bytes, _, _ in buffer.append(bytes) }
    }

    private func write(_ data: Data, to fd: Int32) {
        // Without this, writing to a pipe the child already closed would kill the app with SIGPIPE.
        _ = fcntl(fd, F_SETNOSIGPIPE, 1)
        let channel = DispatchIO(type: .stream, fileDescriptor: fd, queue: queue) { _ in close(fd) }
        writer = channel
        let payload = data.withUnsafeBytes { DispatchData(bytes: $0) }
        channel.write(offset: 0, data: payload, queue: queue) { [self] done, _, _ in
            if done {
                channel.close()
                if writer === channel { writer = nil }
            }
        }
    }

    private func watchExit() {
        let source = DispatchSource.makeProcessSource(identifier: pid, eventMask: .exit, queue: queue)
        source.setEventHandler { [self] in reap(exited: true) }
        exitSource = source
        source.resume()
        // The child may have exited before the source was registered.
        reap()
    }

    /// `exited`: the exit event fired. The kernel can deliver it a moment before the child becomes waitable,
    /// so then a `0` from `waitpid` means "try again shortly", not "still running".
    private func reap(exited: Bool = false) {
        guard exitStatus == nil, pid > 0 else { return }
        var status: Int32 = 0
        var result: pid_t
        repeat { result = waitpid(pid, &status, WNOHANG) } while result == -1 && errno == EINTR
        if result == 0 {
            if exited {
                queue.asyncAfter(deadline: .now() + .milliseconds(2)) { [self] in reap(exited: true) }
            }
            return
        }
        exitStatus = result == pid ? Self.exitCode(from: status) : -1
        exitSource?.cancel()
        exitSource = nil
        // A descendant may keep the pipes open long after the child exited: stop waiting for it.
        queue.asyncAfter(deadline: .now() + Self.drainGrace) { [self] in abandonReaders() }
        finishIfDone()
    }

    private func startTimer() {
        let shortest = [limits.timeout, limits.idleTimeout].compactMap { $0 }.min()
        guard let shortest else { return }
        let seconds = Double(shortest.components.seconds) + Double(shortest.components.attoseconds) / 1e18
        let interval = DispatchTimeInterval.milliseconds(Int(max(0.005, min(1.0, seconds / 4)) * 1000))
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + interval, repeating: interval, leeway: .milliseconds(5))
        timer.setEventHandler { [self] in checkTimeouts() }
        self.timer = timer
        timer.resume()
    }

    private func checkTimeouts() {
        // Once the child has exited only the drain grace applies.
        guard !finished, stopReason == nil, exitStatus == nil else { return }
        let now = ContinuousClock.now
        if let timeout = limits.timeout, now - startedAt >= timeout { stop(.timedOut) }
        if let idle = limits.idleTimeout, now - lastActivity >= idle { stop(.timedOut) }
    }

    // MARK: - Spawning

    private static func makePipe() throws -> [Int32] {
        var fds: [Int32] = [0, 0]
        guard pipe(&fds) == 0 else { throw Failure.launch(String(cString: strerror(errno))) }
        // Never leak these into processes spawned elsewhere in the app.
        for fd in fds { _ = fcntl(fd, F_SETFD, FD_CLOEXEC) }
        return fds
    }

    private func spawn(stdin: Int32?, stdout: Int32, stderr: Int32) throws -> pid_t {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: directory.path, isDirectory: &isDirectory), isDirectory.boolValue
        else { throw Failure.launch("No such directory: \(directory.path)") }

        var actions: posix_spawn_file_actions_t?
        posix_spawn_file_actions_init(&actions)
        defer { posix_spawn_file_actions_destroy(&actions) }
        if let stdin {
            posix_spawn_file_actions_adddup2(&actions, stdin, 0)
        } else {
            posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        }
        posix_spawn_file_actions_adddup2(&actions, stdout, 1)
        posix_spawn_file_actions_adddup2(&actions, stderr, 2)
        posix_spawn_file_actions_addchdir(&actions, directory.path)

        var attributes: posix_spawnattr_t?
        posix_spawnattr_init(&attributes)
        defer { posix_spawnattr_destroy(&attributes) }
        // New session (no controlling TTY, own process group), only fds 0-2 inherited,
        // default signal handlers and an empty signal mask whatever the app uses.
        let flags = POSIX_SPAWN_SETSID | POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK
        posix_spawnattr_setflags(&attributes, Int16(flags))
        var defaults = sigset_t()
        sigemptyset(&defaults)
        for signal in [SIGPIPE, SIGINT, SIGQUIT, SIGTERM, SIGHUP, SIGCHLD, SIGALRM, SIGUSR1, SIGUSR2, SIGTSTP, SIGTTIN, SIGTTOU] {
            sigaddset(&defaults, signal)
        }
        posix_spawnattr_setsigdefault(&attributes, &defaults)
        var mask = sigset_t()
        sigemptyset(&mask)
        posix_spawnattr_setsigmask(&attributes, &mask)

        let argv = ([executable.path] + arguments).map { strdup($0) } + [nil]
        let envp = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer {
            for pointer in argv { free(pointer) }
            for pointer in envp { free(pointer) }
        }
        var pid: pid_t = 0
        let result = posix_spawn(&pid, executable.path, &actions, &attributes, argv, envp)
        guard result == 0 else {
            throw Failure.launch("\(executable.path): \(String(cString: strerror(result)))")
        }
        return pid
    }

    /// `WIFEXITED`/`WEXITSTATUS`; a signal `n` is reported as `128 + n`, like shells do.
    private static func exitCode(from status: Int32) -> Int32 {
        let signal = status & 0x7f
        return signal == 0 ? (status >> 8) & 0xff : 128 + signal
    }
}

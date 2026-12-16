import Foundation

/// Timestamps since the process started, only with `GITENEITOR_TRACE=1` (to measure the launch).
enum Trace {
    static let isEnabled = ProcessInfo.processInfo.environment["GITENEITOR_TRACE"] != nil
    private static var marked = Set<String>()

    /// Writes `label` to stderr the first time it is called.
    static func mark(_ label: String) {
        guard isEnabled, marked.insert(label).inserted else { return }
        let ms = (Date().timeIntervalSince1970 - processStart) * 1000
        FileHandle.standardError.write(Data(String(format: "[trace] %6.0f ms  %@\n", ms, label).utf8))
    }

    private static let processStart: TimeInterval = {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&mib, 4, &info, &size, nil, 0) == 0 else { return Date().timeIntervalSince1970 }
        let start = info.kp_proc.p_un.__p_starttime
        return TimeInterval(start.tv_sec) + TimeInterval(start.tv_usec) / 1_000_000
    }()
}

import Foundation

public struct DiscoveredRepo: Sendable, Hashable, Identifiable {
    public let url: URL
    /// Folder that groups it, relative to the root (`frontend`, `external`…). `nil` if it hangs from the root
    /// (or is the root itself).
    public let group: String?

    public init(url: URL, group: String?) {
        self.url = url
        self.group = group
    }

    public var id: URL { url }
    public var name: String { url.lastPathComponent }
}

/// Finds git repositories under a root folder.
public enum RepoDiscovery {
    /// Folders that are expensive to walk and never group repositories. A repository with one of these
    /// names is still found; only the descent into a plain folder is skipped.
    static let skippedFolders: Set<String> = ["node_modules", "Pods", "DerivedData", "build", "dist", "vendor"]

    /// Repositories under every root, each once. With more than one root, groups start with the root folder's
    /// name (`Developer`, `GitHub/frontend`) so that repositories of different roots never share a group; with a
    /// single root they are relative to it, as in `scan(root:)`. A root that is itself a repository has no group.
    public static func scan(roots: [URL], maxDepth: Int = 3) -> [DiscoveredRepo] {
        let roots = roots.map(\.standardizedFileURL)
        let labels = rootLabels(roots)
        var seen = Set<URL>()
        return zip(roots, labels).flatMap { root, label in
            scan(root: root, maxDepth: maxDepth).compactMap { repo -> DiscoveredRepo? in
                guard seen.insert(repo.url).inserted else { return nil }
                guard roots.count > 1, repo.url != root else { return repo }
                return DiscoveredRepo(url: repo.url, group: [label, repo.group].compactMap { $0 }.joined(separator: "/"))
            }
        }
    }

    /// The name that prefixes each root's groups: its folder name, with as many parent folders as needed to tell
    /// apart roots with the same name (`work/Code`, `personal/Code`).
    static func rootLabels(_ roots: [URL]) -> [String] {
        let components = roots.map { $0.pathComponents.filter { $0 != "/" } }
        var depth = Array(repeating: 1, count: roots.count)
        func label(_ index: Int) -> String {
            components[index].suffix(depth[index]).joined(separator: "/")
        }
        // Each pass lengthens the labels that collide; it ends when all differ or none can grow.
        while true {
            let counts = Dictionary(roots.indices.map { (label($0), 1) }, uniquingKeysWith: +)
            let growable = roots.indices.filter { counts[label($0), default: 0] > 1 && depth[$0] < components[$0].count }
            if growable.isEmpty { break }
            for index in growable { depth[index] += 1 }
        }
        return roots.indices.map { label($0).isEmpty ? "/" : label($0) }
    }

    /// Repositories at most `maxDepth` levels below `root`. If `root` is itself a repository, it is the only result.
    /// Hidden folders, packages and symbolic links are not followed, so there are no loops.
    public static func scan(root: URL, maxDepth: Int = 3) -> [DiscoveredRepo] {
        let root = root.standardizedFileURL
        if isRepository(root) { return [DiscoveredRepo(url: root, group: nil)] }
        var found: [DiscoveredRepo] = []
        visitChildren(of: root, parents: [], maxDepth: maxDepth, found: &found)
        return found.sorted {
            ($0.group ?? "", $0.name.lowercased()) < ($1.group ?? "", $1.name.lowercased())
        }
    }

    /// `.git` may be a folder or a file (linked worktrees and submodules).
    private static func isRepository(_ folder: URL) -> Bool {
        FileManager.default.fileExists(atPath: folder.appending(path: ".git").path)
    }

    /// `parents` are the folders between the root (excluded) and `folder`'s children.
    private static func visitChildren(of folder: URL, parents: [String], maxDepth: Int, found: inout [DiscoveredRepo]) {
        guard parents.count < maxDepth else { return }
        let children = (try? FileManager.default.contentsOfDirectory(
            at: folder,
            includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey],
            options: [.skipsHiddenFiles, .skipsPackageDescendants]
        )) ?? []
        for child in children {
            let values = try? child.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
            guard values?.isDirectory == true, values?.isSymbolicLink != true else { continue }
            if isRepository(child) {
                found.append(DiscoveredRepo(url: child, group: parents.isEmpty ? nil : parents.joined(separator: "/")))
            } else if !skippedFolders.contains(child.lastPathComponent) {
                visitChildren(of: child, parents: parents + [child.lastPathComponent], maxDepth: maxDepth, found: &found)
            }
        }
    }
}

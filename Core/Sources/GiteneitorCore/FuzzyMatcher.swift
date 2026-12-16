import Foundation

/// Subsequence fuzzy search, ignoring case and diacritics.
///
/// "pj898" finds "PROJ-898". Consecutive matches, matches at word starts and at the start of the text
/// score higher.
public enum FuzzyMatcher {
    /// `nil` if `query` is not a subsequence of `candidate`. Higher is better.
    public static func score(_ query: String, in candidate: String) -> Int? {
        score(needle: needle(for: query), in: candidate)
    }

    /// Filters and sorts `items` by score; an empty query returns everything in its order.
    public static func filter<T>(_ items: [T], query: String, key: (T) -> String) -> [T] {
        let needle = needle(for: query)
        guard !needle.isEmpty else { return items }
        return items
            .compactMap { item in score(needle: needle, in: key(item)).map { (item, $0) } }
            .sorted { $0.1 > $1.1 }
            .map(\.0)
    }

    private static func needle(for query: String) -> [Character] {
        Array(normalize(query).filter { !$0.isWhitespace })
    }

    private static func score(needle: [Character], in candidate: String) -> Int? {
        guard !needle.isEmpty else { return 0 }
        let haystack = Array(normalize(candidate))

        var score = 0
        var index = 0
        var previousMatch: Int?
        for char in needle {
            guard let found = haystack[index...].firstIndex(of: char) else { return nil }
            score += 1
            if found == 0 { score += 8 }
            if let previous = previousMatch, found == previous + 1 { score += 5 }
            if found > 0, isBoundary(haystack[found - 1]) { score += 4 }
            score -= min(found - index, 3)
            previousMatch = found
            index = found + 1
        }
        // On a tie, the shorter text wins.
        return score * 100 - haystack.count
    }

    private static func normalize(_ text: String) -> String {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil)
    }

    private static func isBoundary(_ char: Character) -> Bool {
        "/-_. ".contains(char)
    }
}

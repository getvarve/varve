import Foundation

/// How the app writes the figures of database objects: one place for the tree and the overview,
/// in the system's number format.
public enum ObjectFigures {
    /// `5.000` or `5,000`, as the locale groups digits.
    public static func rows(_ count: UInt64, locale: Locale = .current) -> String {
        count.formatted(.number.locale(locale))
    }

    /// `~5.000 rows`: an estimate.
    public static func estimatedRows(_ count: UInt64, locale: Locale = .current) -> String {
        "~\(rows(count, locale: locale)) \(count == 1 ? "row" : "rows")"
    }

    /// `432 kB`, `7,6 MB`: a size on disk, in the units Finder uses.
    public static func bytes(_ count: UInt64, locale: Locale = .current) -> String {
        Int64(clamping: count).formatted(.byteCount(style: .file).locale(locale))
    }
}

public extension ObjectNode {
    /// The short text at the end of the node's row: what the catalog says of it, with the
    /// figures written by ``ObjectFigures``, then its flags (`bigint, not null`). The database
    /// the connection opens says `default` first.
    func hint(locale: Locale = .current) -> String? {
        var parts: [String] = []
        if type == .database, current {
            parts.append("default")
        }
        if rowEstimate != nil || sizeBytes != nil {
            // The catalog's detail holds the same figures in its own format: write them here.
            parts += [note].compactMap(\.self)
            if let rowEstimate {
                parts.append(ObjectFigures.estimatedRows(rowEstimate, locale: locale))
            }
            if let sizeBytes {
                parts.append(ObjectFigures.bytes(sizeBytes, locale: locale))
            }
        } else if let detail, !detail.isEmpty {
            parts.append(detail)
        }
        parts += flags
        return parts.isEmpty ? nil : parts.joined(separator: ", ")
    }
}

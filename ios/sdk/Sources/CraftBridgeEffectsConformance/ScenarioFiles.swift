// What a scenario's own folder takes before a step's calls are made: the folders of the app the step runs
// in, the fixtures placed there, and the folder, the files' texts and what the answer before a request holds
// written into its parameters. Every runner of the corpus stages a scenario this way, so the staging is
// written once, beside the model.

import CraftBridge
import Foundation

/// Where the scenario's folder goes in a text of the corpus: the engine takes absolute paths, and the
/// folder is not known until the scenario runs.
public let containerMarker = "<container>"

/// The folders of an app whose container is `container`, and whose bundle is `bundle`, the app's read-only
/// root: the working folders sit inside the container, each hidden from a listing of it by a leading dot.
public func engineFolders(container: URL, bundle: URL?) -> Folders {
    func path(_ url: URL) -> String { url.path(percentEncoded: false) }
    let hidden = { (name: String) in path(container.appending(path: ".\(name)", directoryHint: .isDirectory)) }
    return Folders(
        container: path(container),
        bundle: bundle.map(path),
        config: hidden("config"),
        cache: hidden("cache"),
        models: hidden("models"),
        staged: hidden("staged"),
        plugins: nil,
        fonts: []
    )
}

extension Fixture {
    /// Copies the fixture from the corpus's folder into the scenario's folder `folder`, with the folder's
    /// path written wherever the file's text says `<container>` when the fixture says it names one.
    public func place(in folder: URL) throws {
        let source = Corpus.file.deletingLastPathComponent().appending(path: from)
        let placed = folder.appending(path: to)
        try FileManager.default.createDirectory(
            at: placed.deletingLastPathComponent(), withIntermediateDirectories: true)
        if namesContainer {
            let text = try String(contentsOf: source, encoding: .utf8)
            try text.replacingScalars(of: containerMarker, with: folder.path(percentEncoded: false))
                .write(to: placed, atomically: true, encoding: .utf8)
        } else {
            try FileManager.default.copyItem(at: source, to: placed)
        }
    }
}

extension String {
    /// The text with `replacement` written wherever its Unicode scalars hold those of `target`, as the desktop
    /// runner and Kotlin write it. Foundation's search otherwise reads whole characters, so it passes over a
    /// `target` whose last character a combining mark follows, which the other runners replace.
    public func replacingScalars(of target: String, with replacement: String) -> String {
        replacingOccurrences(of: target, with: replacement, options: .literal)
    }
}

extension JSONValue {
    /// This value with `text` written wherever a string holds `target`.
    public func replacing(_ target: String, with text: String) -> JSONValue {
        switch self {
        case .string(let value): .string(value.replacingScalars(of: target, with: text))
        case .array(let items): .array(items.map { $0.replacing(target, with: text) })
        case .object(let fields): .object(fields.mapValues { $0.replacing(target, with: text) })
        default: self
        }
    }

    /// The member of `fields` whose key is `token` scalar for scalar, as the desktop runner's `serde_json`
    /// and Kotlin name a member, or nil when there is none. Swift's own `String` equality, which a
    /// `String`-keyed subscript uses, takes canonically equivalent spellings for one key, a composed and a
    /// decomposed accent alike.
    public static func member(of fields: [String: JSONValue], named token: String) -> (
        key: String, value: JSONValue
    )? {
        fields.first { $0.key.unicodeScalars.elementsEqual(token.unicodeScalars) }
    }

    /// The value at `pointer` (RFC 6901), if the document holds one.
    public func value(at pointer: String) -> JSONValue? {
        guard let keys = Self.pointerTokens(pointer) else { return nil }
        var found = self
        for key in keys {
            switch found {
            case .object(let fields):
                guard let next = Self.member(of: fields, named: key)?.value else { return nil }
                found = next
            case .array(let items):
                guard let at = Self.arrayIndex(key), items.indices.contains(at) else { return nil }
                found = items[at]
            default: return nil
            }
        }
        return found
    }

    /// The index into an array `token` names (RFC 6901): `0`, or ASCII digits with no leading zero, never with a
    /// sign; nil for any other token. Swift's own reading of a number takes a sign and leading zeros, neither of
    /// which names an item to the desktop runner's `serde_json`.
    public static func arrayIndex(_ token: String) -> Int? {
        let digits = UInt8(ascii: "0")...UInt8(ascii: "9")
        guard !token.isEmpty, token.utf8.allSatisfy(digits.contains), token == "0" || !token.hasPrefix("0") else {
            return nil
        }
        return Int(token)
    }

    /// The keys and indexes a pointer (RFC 6901) names, in order, each with its escapes read: none for the
    /// empty pointer, which names the whole document, and nil for a text that is no pointer, since every
    /// other pointer starts with a slash. The pointer is read scalar by scalar, as the other runners read it:
    /// read as characters, a slash or an escape that a combining mark follows is part of another character.
    public static func pointerTokens(_ pointer: String) -> [String]? {
        let scalars = pointer.unicodeScalars
        guard let first = scalars.first else { return [] }
        guard first == "/" else { return nil }
        return scalars.dropFirst().split(separator: "/", omittingEmptySubsequences: false).map {
            String(String.UnicodeScalarView($0)).replacingScalars(of: "~1", with: "/")
                .replacingScalars(of: "~0", with: "~")
        }
    }
}

extension Call {
    /// The parameters the request `method` is sent with from the scenario's folder `folder`: `params` with
    /// the folder's path written wherever they say `<container>`, under each key of `files` the text `read`
    /// answers for the file that key names, which is the file's own unless the caller reads another way, and
    /// under each key of `fromAnswer` the value at its pointer (RFC 6901) of `answer`, the answer of the
    /// request just before it in its step, so a call names what that request answered as it answered it. What a
    /// call takes from an answer is as `from-answer.toml` beside the corpus says, which every runner's tests hold
    /// it to: the parameters must be a table before any pointer is read, and the keys are taken in the order of
    /// their Unicode scalars.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` for parameters that take a file and are no object,
    ///   ``CraftError/Io(detail:)`` for a file that does not read, and ``RunnerFailure`` for parameters that
    ///   take from an answer and are no object, or an answer that holds nothing at a pointer, or none: the
    ///   corpus then names a value the plug-in did not answer, which is no failure of the plug-in's.
    public static func parameters(
        of method: String,
        _ params: JSONValue,
        files: [String: String],
        in folder: URL,
        taking fromAnswer: [String: String],
        from answer: JSONValue?,
        reading read: (URL) throws -> String = { try String(contentsOf: $0, encoding: .utf8) }
    ) throws -> JSONValue {
        var sent = params.replacing(containerMarker, with: folder.path(percentEncoded: false))
        for (name, path) in files {
            guard case .object(var fields) = sent else {
                throw CraftError.InvalidParams(detail: "`\(method)`: parameters that take a file must be an object")
            }
            do {
                fields[name] = .string(try read(folder.appending(path: path)))
            } catch {
                throw CraftError.Io(detail: "cannot read \(path): \(error.localizedDescription)")
            }
            sent = .object(fields)
        }
        guard !fromAnswer.isEmpty else { return sent }
        guard case .object(var fields) = sent else {
            throw RunnerFailure(description: "`\(method)`: parameters that take from an answer must be a table")
        }
        for (name, pointer) in fromAnswer.sorted(by: { inScalarOrder($0.key, $1.key) }) {
            let written = try literal(pointer)
            guard let answer else {
                throw RunnerFailure(description: "there is no answer before the call to take \(written) from")
            }
            guard let taken = answer.value(at: pointer) else {
                throw RunnerFailure(description: "the answer before the call holds nothing at \(written)")
            }
            fields[name] = taken
        }
        return .object(fields)
    }
}

/// Whether `one` comes before `other` in the order of their Unicode scalars, which is UTF-8 byte order and the
/// order every runner takes names in: Swift's own `<` orders canonically equivalent spellings as one, the Kelvin
/// sign as a K.
func inScalarOrder(_ one: String, _ other: String) -> Bool {
    one.unicodeScalars.lexicographicallyPrecedes(other.unicodeScalars)
}

/// `text` as a JSON string literal, the one way every runner writes a pointer or a name in a failure: as the
/// desktop runner's `serde_json` writes one, which `JSONEncoder` writes too once it is told to leave a slash as
/// it is.
func literal(_ text: String) throws -> String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = .withoutEscapingSlashes
    return String(decoding: try encoder.encode(text), as: UTF8.self)
}

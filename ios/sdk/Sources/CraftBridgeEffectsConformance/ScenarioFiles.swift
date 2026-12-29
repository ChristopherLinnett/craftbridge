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

    /// The value at `pointer` (RFC 6901), if the document holds one, read by ``pointerTokens(_:)`` and
    /// ``resolve(_:change:)``: nil too for a text that is no pointer, which the corpus's reader refuses before any
    /// scenario runs.
    public func value(at pointer: String) -> JSONValue? {
        guard let tokens = try? Self.pointerTokens(pointer) else { return nil }
        var copy = self
        var found: JSONValue?
        copy.resolve(tokens[...]) { found = $0 }
        return found
    }

    /// Hands `change` the value `tokens`, as ``pointerTokens(_:)`` reads them, name in this one, in place, and
    /// answers whether this one holds a value there; `change` is not called where it holds none. A member of an
    /// object is named by its key's Unicode scalars, as ``JSONKey`` compares keys and as the desktop runner's
    /// `serde_json` and Kotlin name one. An item of an array is named by its index as RFC 6901
    /// writes one (``arrayIndex(_:)``). Set to nil, the value is taken out of its object, or left null in its
    /// array, so the items after it keep their places. It is the one walk a pointer's tokens take, a reading among
    /// them, made on a copy, so what a token names is decided here alone.
    @discardableResult
    public mutating func resolve(_ tokens: ArraySlice<String>, change: (inout JSONValue?) -> Void) -> Bool {
        var found: JSONValue? = self
        let held = Self.resolve(&found, tokens, change)
        self = found ?? .null
        return held
    }

    private static func resolve(
        _ value: inout JSONValue?, _ tokens: ArraySlice<String>, _ change: (inout JSONValue?) -> Void
    ) -> Bool {
        guard let token = tokens.first else {
            change(&value)
            return true
        }
        switch value {
        case .object(var fields)?:
            let key = JSONKey(token)
            guard let member = fields[key] else { return false }
            var inner: JSONValue? = member
            guard resolve(&inner, tokens.dropFirst(), change) else { return false }
            fields[key] = inner
            value = .object(fields)
        case .array(var items)?:
            guard let at = arrayIndex(token), items.indices.contains(at) else { return false }
            var inner: JSONValue? = items[at]
            guard resolve(&inner, tokens.dropFirst(), change) else { return false }
            items[at] = inner ?? .null
            value = .array(items)
        default:
            return false
        }
        return true
    }

    /// The index into an array `token` names (RFC 6901): `0`, or ASCII digits with no leading zero, never with a
    /// sign; nil for any other token. Swift's own reading of a number takes a sign and leading zeros, neither of
    /// which names an item to the desktop runner's `serde_json`.
    private static func arrayIndex(_ token: String) -> Int? {
        let digits = UInt8(ascii: "0")...UInt8(ascii: "9")
        guard !token.isEmpty, token.utf8.allSatisfy(digits.contains), token == "0" || !token.hasPrefix("0") else {
            return nil
        }
        return Int(token)
    }

    /// The reference tokens `pointer` names (RFC 6901), in order, each with its escapes read: the one parser of a
    /// pointer the runners here have. The empty pointer names the whole document and has none; any other starts
    /// with a slash, and each slash begins a token. In a token a `~` stands only in `~0`, a tilde, and `~1`, a
    /// slash, so a `~` followed by anything else or by nothing is refused rather than read as itself, which would
    /// let a malformed pointer name a key that holds that text; `~1` is read before `~0`, as RFC 6901 §4 orders it.
    /// The pointer is read scalar by scalar, as the other runners read it: read as characters, a slash or an escape
    /// that a combining mark follows is part of another character.
    ///
    /// - Throws: ``RunnerFailure`` naming the pointer and why RFC 6901 refuses it, in the words every runner's
    ///   reader refuses it with.
    public static func pointerTokens(_ pointer: String) throws -> [String] {
        let scalars = pointer.unicodeScalars
        guard let first = scalars.first else { return [] }
        func refused(_ why: String) throws -> RunnerFailure {
            RunnerFailure(description: "\(try literal(pointer)) is no RFC 6901 pointer: \(why)")
        }
        guard first == "/" else { throw try refused("it neither is empty nor starts with a slash") }
        return try scalars.dropFirst().split(separator: "/", omittingEmptySubsequences: false).map { token in
            let escapes = token.split(separator: "~", omittingEmptySubsequences: false).dropFirst()
            guard escapes.allSatisfy({ $0.first == "0" || $0.first == "1" }) else {
                throw try refused("a ~ in it is followed by neither 0 nor 1")
            }
            return String(String.UnicodeScalarView(token)).replacingScalars(of: "~1", with: "/")
                .replacingScalars(of: "~0", with: "~")
        }
    }
}

extension JSONValue {
    /// The value's canonical text, as every runner writes a value in a failure: `runner-rules.toml` beside the corpus
    /// describes it and holds it case by case, which every runner's tests hold theirs to.
    public func canonicalText() throws -> String {
        switch self {
        case .null: return "null"
        case .bool(let value): return "\(value)"
        // Adding zero takes a zero's sign off.
        case .number(let value): return (value + 0).formatted(fewestDigits)
        case .string(let value): return try literal(value)
        case .array(let items): return "[\(try items.map { try $0.canonicalText() }.joined(separator: ","))]"
        case .object(let fields):
            let members = try fields.sorted { $0.key < $1.key }.map {
                "\(try literal($0.key.text)):\(try $0.value.canonicalText())"
            }
            return "{\(members.joined(separator: ","))}"
        }
    }
}

/// A number in the fewest digits that read back as it, never more than 17, all of them written out.
private let fewestDigits = FloatingPointFormatStyle<Double>.number.grouping(.never)
    .precision(.significantDigits(1...17)).locale(Locale(identifier: "en_US_POSIX"))

extension Call {
    /// The parameters the request `method` is sent with from the scenario's folder `folder`: `params` with
    /// the folder's path written wherever they say `<container>`, under each key of `files` the text `read`
    /// answers for the file that key names, which is the file's own unless the caller reads another way (the
    /// files are read in the order of their keys' Unicode scalars, so the first that cannot be is named), and
    /// under each key of `fromAnswer` the reference at its pointer (RFC 6901) of `answer`, the answer of the
    /// request just before it in its step, a whole number sent as an integer, so a call names an item that
    /// request answered with no number copied by hand. What a call takes from an answer is as `from-answer.toml`
    /// beside the corpus says, which every runner's tests hold it to: the parameters must be a table before any
    /// pointer is read, and the keys are taken in the order of their Unicode scalars.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` for parameters that take a file and are no object,
    ///   ``CraftError/Io(detail:)`` for a file that does not read, and ``RunnerFailure`` for parameters that
    ///   take from an answer and are no object, or an answer that holds nothing at a pointer, or no reference,
    ///   or none: the corpus then names a value the plug-in did not answer, or one it is never sent, which is no
    ///   failure of the plug-in's. A pointer RFC 6901 does not allow is refused when the corpus is read, before
    ///   any call is made.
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
        for (name, path) in files.sorted(by: { inScalarOrder($0.key, $1.key) }) {
            guard case .object(var fields) = sent else {
                throw CraftError.InvalidParams(detail: "`\(method)`: parameters that take a file must be an object")
            }
            do {
                fields[JSONKey(name)] = .string(try read(folder.appending(path: path)))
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
            let tokens = try JSONValue.pointerTokens(pointer)
            guard var held = answer else {
                throw RunnerFailure(description: "there is no answer before the call to take \(written) from")
            }
            var taken: JSONValue?
            held.resolve(tokens[...]) { taken = $0 }
            guard let taken else {
                throw RunnerFailure(description: "the answer before the call holds nothing at \(written)")
            }
            guard let reference = taken.reference else {
                throw RunnerFailure(
                    description: """
                        the answer before the call holds no reference at \(written): \
                        a reference is a whole number from 0 to \(largestReference)
                        """)
            }
            // Made from the whole number, so a negative zero goes as 0, which `JSONEncoder` would write `-0`.
            fields[JSONKey(name)] = .number(Double(reference))
        }
        return .object(fields)
    }
}

/// The largest reference a call takes from an answer, 2^53 - 1: Swift's JSON reads every number as a double, and
/// this is the last whole number whose double no other whole number is read as (2^53 + 1 is read as 2^53), so a
/// larger one could reach the plug-in as its neighbour.
let largestReference: UInt64 = (1 << 53) - 1

extension JSONValue {
    /// The value as a reference: a whole number from 0 to 2^53 - 1, however the answer wrote it (`7`, `7.0`,
    /// `-0`, `1e3`), or nil for any other value. Every number is read as the nearest double, so past 2^52, where
    /// every double is whole, a number written with a fraction is the whole number nearest it, as it is on every
    /// runner.
    var reference: UInt64? {
        guard case .number(let real) = self, let whole = UInt64(exactly: real), whole <= largestReference else {
            return nil
        }
        return whole
    }
}

/// Whether the name `one` comes before `other` in the order every runner takes names in, that of their Unicode
/// scalars, as ``JSONKey`` orders keys: Swift's own `<` orders canonically equivalent spellings as one, the Kelvin
/// sign as a K.
func inScalarOrder(_ one: String, _ other: String) -> Bool {
    JSONKey(one) < JSONKey(other)
}

/// `text` as a JSON string literal, the one way every runner writes a pointer or a name in a failure: as the
/// desktop runner's `serde_json` writes one, which `JSONEncoder` writes too once it is told to leave a slash as
/// it is.
func literal(_ text: String) throws -> String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = .withoutEscapingSlashes
    return String(decoding: try encoder.encode(text), as: UTF8.self)
}

// The JSON the native boundary speaks, and the values every Craft app's calls are made of.

import CraftBridgeFFI
import Foundation

/// A JSON value: what a request carries to the engine and what its reply holds.
///
/// ``init(jsonText:)`` reads one from JSON text and ``jsonText()`` writes it, and both keep every key of an object, as
/// ``JSONKey`` tells keys apart. A `Decoder` and an `Encoder` name a member by a `String`, which takes two such keys
/// for one where they differ only in how an accent is composed: `JSONDecoder` hands over one of the two members, and
/// a value that holds both is refused by ``encode(to:)``.
public enum JSONValue: Sendable, Hashable, Codable {
    /// JSON's `null`.
    case null
    /// A JSON boolean.
    case bool(Bool)
    /// A JSON number. JSON has one number type, so integers are carried as `Double`.
    case number(Double)
    /// A JSON string.
    case string(String)
    /// A JSON array.
    case array([JSONValue])
    /// A JSON object: its members by their keys.
    case object([JSONKey: JSONValue])

    /// Reads the value JSON holds, whichever kind it is. The members of an object are those the decoder tells apart
    /// by a `String`; ``init(jsonText:)`` keeps every one the text holds.
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSONValue].self) {
            self = .array(value)
        } else {
            self = JSONValue(members: try container.decode([String: JSONValue].self).lazy.map { ($0.key, $0.value) })
        }
    }

    /// Writes the value as JSON.
    ///
    /// - Throws: `EncodingError.invalidValue` for an object with two keys that are one `String`, of which the encoder
    ///   would write one: ``jsonText()`` writes both.
    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let members):
            let named = Dictionary(members.map { ($0.key.text, $0.value) }, uniquingKeysWith: { first, _ in first })
            guard named.count == members.count else {
                throw EncodingError.invalidValue(
                    self,
                    .init(
                        codingPath: encoder.codingPath,
                        debugDescription: "the object holds two keys that are one `String`: `jsonText()` writes both"))
            }
            try container.encode(named)
        }
    }
}

extension JSONValue: ExpressibleByNilLiteral {
    /// `nil` is JSON's `null`.
    public init(nilLiteral: ()) { self = .null }
}

extension JSONValue: ExpressibleByBooleanLiteral {
    /// A boolean literal is a JSON boolean.
    public init(booleanLiteral value: Bool) { self = .bool(value) }
}

extension JSONValue: ExpressibleByIntegerLiteral {
    /// An integer literal is a JSON number.
    public init(integerLiteral value: Int) { self = .number(Double(value)) }
}

extension JSONValue: ExpressibleByFloatLiteral {
    /// A floating-point literal is a JSON number.
    public init(floatLiteral value: Double) { self = .number(value) }
}

extension JSONValue: ExpressibleByStringLiteral {
    /// A string literal is a JSON string.
    public init(stringLiteral value: String) { self = .string(value) }
}

extension JSONValue: ExpressibleByArrayLiteral {
    /// An array literal is a JSON array.
    public init(arrayLiteral elements: JSONValue...) { self = .array(elements) }
}

extension JSONValue: ExpressibleByDictionaryLiteral {
    /// A dictionary literal is a JSON object; a key written twice keeps its last value.
    public init(dictionaryLiteral elements: (String, JSONValue)...) {
        self.init(members: elements)
    }

    /// The object of `members`, each under the key its name spells; a key given twice keeps its last value.
    private init(members: some Sequence<(String, JSONValue)>) {
        self = .object(Dictionary(members.lazy.map { (JSONKey($0), $1) }, uniquingKeysWith: { _, last in last }))
    }
}

/// A value that is passed to an engine as JSON.
public protocol JSONRepresentable: Sendable {
    /// The value as the engine takes it.
    var jsonValue: JSONValue { get }
}

extension JSONValue: JSONRepresentable {
    /// A JSON value is its own JSON.
    public var jsonValue: JSONValue { self }
}

extension Bool: JSONRepresentable {
    /// A JSON boolean.
    public var jsonValue: JSONValue { .bool(self) }
}

extension Double: JSONRepresentable {
    /// A JSON number.
    public var jsonValue: JSONValue { .number(self) }
}

extension String: JSONRepresentable {
    /// A JSON string.
    public var jsonValue: JSONValue { .string(self) }
}

extension Array: JSONRepresentable where Element: JSONRepresentable {
    /// A JSON array of the elements in their order, each as the engine takes it.
    public var jsonValue: JSONValue { .array(map(\.jsonValue)) }
}

/// A value the engine takes as a word, passed as that word.
public protocol JSONStringRepresentable: JSONRepresentable, RawRepresentable<String> {}

extension JSONStringRepresentable {
    /// The word, as a JSON string.
    public var jsonValue: JSONValue { .string(rawValue) }
}

/// A point or size in two dimensions, passed as `[x, y]`.
public struct Vec2: Sendable, Hashable, JSONRepresentable {
    /// The first component.
    public var x: Double
    /// The second component.
    public var y: Double

    /// A vector of the given components.
    public init(_ x: Double, _ y: Double) {
        self.x = x
        self.y = y
    }

    /// The components as a JSON array.
    public var jsonValue: JSONValue { [.number(x), .number(y)] }
}

/// A point or size in three dimensions, passed as `[x, y, z]`.
public struct Vec3: Sendable, Hashable, JSONRepresentable {
    /// The first component.
    public var x: Double
    /// The second component.
    public var y: Double
    /// The third component.
    public var z: Double

    /// A vector of the given components.
    public init(_ x: Double, _ y: Double, _ z: Double) {
        self.x = x
        self.y = y
        self.z = z
    }

    /// The components as a JSON array.
    public var jsonValue: JSONValue { [.number(x), .number(y), .number(z)] }
}

/// A colour, passed as `[r, g, b]` or as a hexadecimal string.
public enum CraftColor: Sendable, Hashable, JSONRepresentable {
    /// Red, green and blue, as the engine reads them.
    case rgb(Double, Double, Double)
    /// A hexadecimal colour such as `"#ff8800"`.
    case hex(String)

    /// The colour as the engine takes it.
    public var jsonValue: JSONValue {
        switch self {
        case .rgb(let red, let green, let blue): [.number(red), .number(green), .number(blue)]
        case .hex(let value): .string(value)
        }
    }
}

extension JSONValue {
    /// The value as JSON text: every number, string and word as `JSONEncoder` writes it, and every member of an
    /// object, in no order to rely on. It is the text a call's parameters cross the boundary in.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` for a value holding NaN or an infinity, the one value a
    ///   `JSONValue` can hold that JSON has no number for, and for one whose arrays and objects stand more than 256 deep
    ///   in one another, as ``init(jsonText:)`` reads no text that deep.
    public func jsonText() throws -> String {
        var text = Data()
        do {
            try write(to: &text, with: JSONEncoder(), at: 0)
        } catch is TooDeep {
            throw CraftError.InvalidParams(
                detail: "the parameters hold arrays and objects more than \(JSONReader.deepest) deep in one another")
        } catch {
            throw CraftError.InvalidParams(
                detail: "the parameters hold NaN or an infinity, which JSON has no number for")
        }
        return String(decoding: text, as: UTF8.self)
    }

    /// The value's arrays and objects stand deeper in one another than ``JSONReader/deepest``.
    private struct TooDeep: Error {}

    /// Writes the value to `text`, where it stands inside `depth` arrays and objects. `JSONEncoder` gathers an object's
    /// members by `String`, so of two keys that are one `String` it would write one: the brackets and the braces are
    /// written here, and everything inside them, the keys too, is the encoder's own text.
    private func write(to text: inout Data, with encoder: JSONEncoder, at depth: Int) throws {
        let isFull = depth == JSONReader.deepest
        switch self {
        case .array where isFull, .object where isFull: throw TooDeep()
        case .array(let items):
            text.append(UInt8(ascii: "["))
            for (at, item) in items.enumerated() {
                if at > 0 { text.append(UInt8(ascii: ",")) }
                try item.write(to: &text, with: encoder, at: depth + 1)
            }
            text.append(UInt8(ascii: "]"))
        case .object(let members):
            text.append(UInt8(ascii: "{"))
            for (at, member) in members.enumerated() {
                if at > 0 { text.append(UInt8(ascii: ",")) }
                text.append(try encoder.encode(member.key.text))
                text.append(UInt8(ascii: ":"))
                try member.value.write(to: &text, with: encoder, at: depth + 1)
            }
            text.append(UInt8(ascii: "}"))
        case .number(let value): text.append(try encoder.encode(value))
        case .string(let value): text.append(try encoder.encode(value))
        case .null, .bool: text.append(try encoder.encode(self))
        }
    }

    /// The value the JSON `text` holds, with every member of every object in it and every scalar of every string. A
    /// number is the double nearest what the text says, and a key written twice keeps its last value.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` for text that is not JSON, that holds a number past every
    ///   double, or whose arrays and objects stand more than 256 deep in one another.
    public init(jsonText text: String) throws {
        do {
            self = try JSONReader.value(of: text)
        } catch {
            throw CraftError.InvalidParams(detail: "the text is not JSON")
        }
    }

    /// The value an engine's reply `text` holds. The engine answers with JSON alone, so text that is none is the
    /// engine's own failure.
    package init(reply text: String) throws {
        do {
            try self.init(jsonText: text)
        } catch {
            throw CraftError.Internal(detail: "the engine answered with text that is not JSON")
        }
    }
}

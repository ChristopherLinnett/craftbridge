// Every item reference the conformance corpus writes, made with the form of `ItemReference` that writes it and
// written as the SDK sends it: the list is the one the `effects-corpus-references` generator writes from the
// corpus, beside it, so a reference the corpus gains joins it with no edit here, and a form the SDK cannot make
// fails naming it.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeEffectsConformance
import Foundation
import Testing

/// The corpus's references, as the generator lists them.
private struct CorpusReferences: Decodable {
    /// One reference of the corpus.
    struct Reference: Decodable {
        /// The word the facade model names the form that writes it by.
        let form: String
        /// What the form names: a number, or a name's text.
        let argument: JSONValue
        /// The JSON text the corpus writes.
        let text: String
    }

    let references: [Reference]

    /// The list's file, in the corpus's folder, found as the corpus is.
    static let file = conformanceFile("references/generated/references.json")
}

/// The SDK's form of `reference`, or nil where `ItemReference` has no form of that word for that argument.
private func made(_ reference: CorpusReferences.Reference) -> ItemReference? {
    switch (reference.form, reference.argument) {
    case ("number", .number(let number)): Int(exactly: number).map(ItemReference.number)
    case ("place", .number(let place)): Int(exactly: place).map(ItemReference.place)
    case ("name", .string(let name)): .name(name)
    case ("id", .number(let id)): Int(exactly: id).map(ItemReference.id)
    default: nil
    }
}

@Suite struct ItemReferenceTests {
    @Test func everyReferenceOfTheCorpusIsWrittenWithItsFormAsTheCorpusWritesIt() throws {
        let listed = try JSONDecoder().decode(CorpusReferences.self, from: Data(contentsOf: CorpusReferences.file))
        #expect(!listed.references.isEmpty, "the list holds no reference")
        for reference in listed.references {
            guard let form = made(reference) else {
                Issue.record("ItemReference has no form `\(reference.form)` of \(reference.argument)")
                continue
            }
            #expect(try form.jsonValue.jsonText() == reference.text, "\(form)")
        }
    }
}

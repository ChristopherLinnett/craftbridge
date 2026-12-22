// A typed call that names a composition with `comp` acts in that composition while another one is active.
// The facade lists `comp` for every command the codegen's probe reads acting in the composition it names,
// `layer.timing` among them, so the call needs nothing in `extra`.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing

private typealias Comp = EffectsEngine.CompCommands
private typealias Layer = EffectsEngine.LayerCommands

/// What `comp.info` answers that these checks read: the composition's name and where its first layer starts.
private struct Composition: Equatable {
    let name: String
    let firstLayerStart: Double
}

/// An answer of `comp.info` that holds no ``Composition``.
private struct UnreadAnswer: Error {
    let answer: JSONValue
}

/// What `comp.info` answers for `comp`, the active composition when `comp` is nil.
private func info(_ engine: EffectsEngine, of comp: ItemReference? = nil) async throws -> Composition {
    let answer = try await engine.comp.info(comp: comp)
    guard case .object(let fields) = answer, case .string(let name)? = fields["name"],
        case .array(let layers)? = fields["layers"], case .object(let first)? = layers.first,
        case .number(let start)? = first["start"]
    else { throw UnreadAnswer(answer: answer) }
    return Composition(name: name, firstLayerStart: start)
}

@Suite struct NamedCompositionTests {
    @Test func aTypedLayerTimingThatNamesACompositionMovesThatCompositionsLayerAlone() async throws {
        try await withEngine("named-composition") { engine, _ in
            _ = try await engine.run([
                Comp.newStep(name: "Target", width: 32, height: 18, frameRate: 10, duration: 2),
                Layer.newSolidStep(name: "Target layer"),
                Comp.newStep(name: "Other", width: 48, height: 27, frameRate: 10, duration: 2),
                Layer.newSolidStep(name: "Other layer"),
            ])
            // A call that dropped `comp` would move the active composition's layer: the other one, made last.
            #expect(try await info(engine).name == "Other")
            _ = try await engine.layer.timing(layers: [.place(1)], delta: 0.5, comp: ItemReference.name("Target"))
            #expect(try await info(engine, of: "Target") == Composition(name: "Target", firstLayerStart: 0.5))
            #expect(try await info(engine, of: "Other") == Composition(name: "Other", firstLayerStart: 0))
        }
    }
}

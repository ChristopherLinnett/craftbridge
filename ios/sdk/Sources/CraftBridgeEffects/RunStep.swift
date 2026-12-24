// One step of `run` or of the engine's batch command, and the calls that take typed ones.

import CraftBridge

/// One step of `run` or of the batch command: the command's id and the parameters it
/// takes. The generated steps (`EffectsEngine.LayerCommands.newTextStep(...)`) make one from the keys their call is
/// typed by; a step an app writes by hand is made from its id and its parameters, and the two mix in one list.
public struct RunStep: Sendable, Equatable {
    /// The command's id.
    public let command: String

    /// The parameters the command takes.
    public let params: JSONValue

    /// A step of the command `command` over `params`, for a command no generated step covers.
    public init(_ command: String, params: JSONValue = [:]) {
        self.command = command
        self.params = params
    }

    /// The step of the command `command` over the keys the caller typed in `keys` and the untyped ones in
    /// `extra`, joined as ``given(_:over:)`` joins them for a call, so a step and a call given the same
    /// arguments carry the same keys.
    init(_ command: String, _ keys: KeyValuePairs<JSONKey, JSONValue?>, extra: [JSONKey: JSONValue]) {
        self.init(command, params: given(keys, over: extra))
    }

    /// The step as `run` and the batch command carry it: its id and its parameters in one object.
    var envelope: JSONValue {
        ["command": .string(command), "params": params]
    }
}

extension EffectsEngine {
    /// Runs the typed steps in order through the engine's `run`, as `run` runs untyped ones, and
    /// returns the reply `run` answers the whole run with. A list may mix the generated steps with ones made by
    /// hand.
    public func run(_ steps: [RunStep]) async throws -> JSONValue {
        try await request("run", ["steps": .array(steps.map(\.envelope))])
    }
}

extension EffectsEngine.EngineCommands {
    /// Runs the typed steps in order as one undo step named `label` through the engine's batch command. A list
    /// may mix the generated steps with ones made by hand; a step may name an earlier step's result as the
    /// engine's batch syntax allows, by a value an app writes. A step whose documentation puts it in `run`
    /// alone, ``batchStep(steps:label:atomic:extra:)`` among them, fails the batch when the batch reaches it.
    /// When a step fails, an `atomic` batch, the default, puts back the project, its history and its editor
    /// state, and nothing else; the iOS guide's "Opening a project" says what stays.
    public func batchSteps(
        _ steps: [RunStep],
        label: JSONValue? = nil,
        atomic: Bool? = nil,
        extra: [JSONKey: JSONValue] = [:]
    ) async throws -> JSONValue {
        try await batch(steps: .array(steps.map(\.envelope)), label: label, atomic: atomic, extra: extra)
    }
}

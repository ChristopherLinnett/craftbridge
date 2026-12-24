// The template calls of the EffectCraft API. `templates.open` and `templates.render` extend the
// generated `templates` namespace rather than ``EffectsEngine``, so `engine.templates.open(…)` keeps the
// shape plan §5 writes: the engine's `templates` is the namespace, and a hand-written member of the engine
// with that name would stand beside it, which the compiler refuses only for a property or a call with no
// arguments and the `swift_build` stage refuses for every other.

import CraftBridge
import Foundation

extension EffectsEngine.TemplatesCommands {
    /// Opens the template at `template` as a live instance and answers it as a ``TemplateInstance``,
    /// through the engine's `template.open`. `values` sets controls as the instance is made, the same
    /// values `template.open` takes; ``TemplateInstance/set(_:_:)`` and
    /// ``TemplateInstance/set(_:media:)`` set them after the open. The answer carries the wrapper
    /// composition the instance plays in, the identity the engine gave the instance, which the settings
    /// after the open name, and the warnings of the fonts the phone lacks.
    public func open(_ template: URL, values: [JSONKey: JSONValue] = [:]) async throws -> TemplateInstance {
        let reply = try await engine.request(
            "template.open",
            given(["template": .string(template.path(percentEncoded: false)), "values": valuesKey(values)])
        )
        let answer = fields(of: reply)
        guard case .number(let value)? = answer["comp"], let id = Int(exactly: value) else {
            throw CraftError.Internal(detail: "`template.open`: the answer named no composition")
        }
        let comp = ItemReference.number(id)
        // A number, or null for a template with no control an instance can set, which the engine gives no
        // identity.
        let instance: JSONValue
        switch answer["instance"] {
        case .number(let identity)?: instance = .number(identity)
        case .null?: instance = .null
        default: throw CraftError.Internal(detail: "`template.open`: the answer named no instance")
        }
        var warnings: [JSONValue] = []
        if case .array(let items)? = answer["warnings"] {
            warnings = items
        }
        return TemplateInstance(engine: engine, comp: comp, instance: instance, warnings: warnings)
    }

    /// Opens the template at `template` afresh and exports the instance through the engine's
    /// `template.render`, answering the ``ExportJob`` that carries it: the run exports to `output` as
    /// `format`, which is a word the render queue knows a format by, since the render goes through the
    /// queue; leaving `format` out takes the word of `output`'s extension. `values` sets the controls
    /// as the instance is made, `progress` hears what the render reports, and `extra` carries the
    /// request's other fields the way `export` takes them; the engine checks every key. The answer's
    /// `warnings` name the template's layers whose font the phone lacks and, where `allowMissingEffects`
    /// let the render leave effects out, those that lost one. Unlike ``open(_:values:)`` a render names
    /// no composition of the session: its instance is fresh. Once the render has started, the instance stays
    /// in the project, as the active composition, however the render ends; a render refused before that
    /// leaves the project and its undo history as they were.
    public func render(
        _ template: URL,
        values: [JSONKey: JSONValue] = [:],
        to output: URL,
        format: EffectsEngine.RenderQueueCommands.AddFormat? = nil,
        progress: @escaping ProgressHandler = { _, _, _ in },
        extra: [JSONKey: JSONValue] = [:]
    ) async throws -> ExportJob {
        try await engine.job(
            "template.render", renderParams(template, values: values, to: output, format: format, extra: extra),
            progress: progress)
    }

    /// Renders as ``render(_:values:to:format:progress:extra:)`` does, and holds the job from its first
    /// moment, as ``EffectsEngine/exportHeld(_:to:format:progress:extra:)`` starts an export: the word
    /// reaches the engine's background controller in the very step that takes the job in, so the app
    /// standing under a task of the system's starts the render already held.
    public func renderHeld(
        _ template: URL,
        values: [JSONKey: JSONValue] = [:],
        to output: URL,
        format: EffectsEngine.RenderQueueCommands.AddFormat? = nil,
        progress: @escaping ProgressHandler = { _, _, _ in },
        extra: [JSONKey: JSONValue] = [:]
    ) async throws -> ExportJob {
        return try await engine.jobHeld(
            "template.render", renderParams(template, values: values, to: output, format: format, extra: extra),
            progress: progress)
    }

    /// The `template.render` parameters both render doors start their job with. A render names no
    /// composition: the engine refuses one, since the template renders an instance of its own.
    private func renderParams(
        _ template: URL,
        values: [JSONKey: JSONValue],
        to output: URL,
        format: EffectsEngine.RenderQueueCommands.AddFormat?,
        extra: [JSONKey: JSONValue]
    ) -> JSONValue {
        let request = engine.exportRequest(comp: nil, to: output, format: format, extra: extra)
        return given([
            "template": .string(template.path(percentEncoded: false)),
            "values": valuesKey(values),
            "output": request,
        ])
    }
}

/// An opened template instance: the composition it plays in and the controls to set on it. Every use names
/// the instance by the identity the engine gave it, and only by that: the engine refuses a use of an instance
/// that has gone — its project replaced, or an undo, a history jump or a delete removed it — as
/// ``CraftError/NotFound(detail:)``, in its own words, and changes nothing. A template none of whose controls
/// an instance can set opens with no identity, and every use of it is refused as not found, in the words the
/// engine refuses a control it lacks with, and sends nothing.
public final class TemplateInstance: Sendable {
    private let engine: EffectsEngine

    /// The instance's identity, as `template.open` answered it: a number, or null when the template has no
    /// control an instance can set.
    private let instance: JSONValue

    /// The wrapper composition the instance plays in: what a preview or ``EffectsEngine/export(_:to:format:progress:extra:)``
    /// takes as the composition to show or export.
    public let comp: ItemReference

    /// The template's text layers whose font the phone lacks, as the open reported them: the engine
    /// substituted a fallback face for each and says nothing else.
    public let warnings: [JSONValue]

    init(engine: EffectsEngine, comp: ItemReference, instance: JSONValue, warnings: [JSONValue]) {
        self.engine = engine
        self.comp = comp
        self.instance = instance
        self.warnings = warnings
    }

    /// The identity every use names, or the refusal of a use of `control` on an instance with none.
    private func identity(using control: String) throws -> JSONValue {
        guard case .number = instance else {
            throw CraftError.NotFound(detail: noControl(control))
        }
        return instance
    }

    /// Sets the control `control` to `value`, the way the engine sets a control on the instance, and throws
    /// its refusal as the engine words it.
    public func set(_ control: String, _ value: JSONValue) async throws {
        let instance = try identity(using: control)
        _ = try await engine.essential.set(instance: instance, control: .name(control), value: value)
    }

    /// Sets the media control `control` to the file at `media` through the engine's `template.setMedia`,
    /// which imports the file and points the control at it as a media value given to `template.open` is
    /// applied, and throws its refusal as the engine words it.
    public func set(_ control: String, media: URL) async throws {
        let instance = try identity(using: control)
        _ = try await engine.request(
            "template.setMedia",
            given([
                "instance": instance, "control": .string(control), "path": .string(media.path(percentEncoded: false)),
            ])
        )
    }
}

/// The `values` key of an open or a render: left out when no control is given a value, as the engine
/// reads a missing key.
private func valuesKey(_ values: [JSONKey: JSONValue]) -> JSONValue? {
    values.isEmpty ? nil : .object(values)
}

/// The fields an answer carries, or none when it is not an object: what names a reply by key never
/// refuses the call, and a reply without the name reads as the call not naming it.
private func fields(of reply: JSONValue) -> [JSONKey: JSONValue] {
    if case .object(let fields) = reply {
        return fields
    }
    return [:]
}

/// The words the engine refuses a control an instance lacks with, `essential.set`'s own, for an instance that
/// has no control to set, so its list of the controls there are is empty: the sentence the Kotlin sibling
/// gives too, so an app's user hears it alike on either platform.
private func noControl(_ control: String) -> String {
    "essential.set: no control named `\(control)` (controls: )"
}

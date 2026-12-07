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
    /// composition the instance plays in, the wrapper's layer that holds the template, which the settings
    /// after the open name, and the warnings of the fonts the phone lacks. The instance keeps the project's
    /// identity, read before the open is sent, and a failed read fails the open before it is sent:
    /// ``TemplateInstance`` says what becomes of an instance when that project is replaced.
    public func open(_ template: URL, values: [String: JSONValue] = [:]) async throws -> TemplateInstance {
        // Read before the open, so the identity is never a later project's than the ids the open answers.
        let openedUnder = try await projectEpoch(engine)
        let reply = try await engine.request(
            "template.open",
            given(["template": .string(template.path(percentEncoded: false)), "values": valuesKey(values)])
        )
        let answer = fields(of: reply)
        guard case .number(let value)? = answer["comp"], let id = Int(exactly: value) else {
            throw CraftError.Internal(detail: "`template.open`: the answer named no composition")
        }
        let comp = ItemReference.number(id)
        guard let instance = answer["instance"], case .number = instance else {
            throw CraftError.Internal(detail: "`template.open`: the answer named no instance")
        }
        var warnings: [JSONValue] = []
        if case .array(let items)? = answer["warnings"] {
            warnings = items
        }
        return TemplateInstance(
            engine: engine, comp: comp, instance: instance, warnings: warnings, openedUnder: openedUnder)
    }

    /// Opens the template at `template` afresh and exports the instance through the engine's
    /// `template.render`, answering the ``ExportJob`` that carries it: the run exports to `output` as
    /// `format`, which is a word the render queue knows a format by, since the render goes through the
    /// queue; leaving `format` out takes the word of `output`'s extension. `values` sets the controls
    /// as the instance is made, `progress` hears what the render reports, and `extra` carries the
    /// request's other fields the way `export` takes them; the engine checks every key. Unlike
    /// ``open(_:values:)`` a render names no composition of the session: its instance is fresh.
    public func render(
        _ template: URL,
        values: [String: JSONValue] = [:],
        to output: URL,
        format: EffectsEngine.RenderQueueCommands.AddFormat? = nil,
        progress: @escaping ProgressHandler = { _, _, _ in },
        extra: [String: JSONValue] = [:]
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
        values: [String: JSONValue] = [:],
        to output: URL,
        format: EffectsEngine.RenderQueueCommands.AddFormat? = nil,
        progress: @escaping ProgressHandler = { _, _, _ in },
        extra: [String: JSONValue] = [:]
    ) async throws -> ExportJob {
        return try await engine.jobHeld(
            "template.render", renderParams(template, values: values, to: output, format: format, extra: extra),
            progress: progress)
    }

    /// The `template.render` parameters both render doors start their job with. A render names no
    /// composition: the engine refuses one, since the template renders an instance of its own.
    private func renderParams(
        _ template: URL,
        values: [String: JSONValue],
        to output: URL,
        format: EffectsEngine.RenderQueueCommands.AddFormat?,
        extra: [String: JSONValue]
    ) -> JSONValue {
        let request = engine.exportRequest(comp: nil, to: output, format: format, extra: extra)
        return given([
            "template": .string(template.path(percentEncoded: false)),
            "values": valuesKey(values),
            "output": request,
        ])
    }
}

/// An opened template instance: the composition it plays in and the controls to set on it. The engine
/// keeps the instance in its session only for the life of that project. The open reads the project's
/// `projectEpoch` through `info` before it sends `template.open`, and the instance keeps it; every use —
/// ``set(_:_:)`` and ``set(_:media:)`` alike — reads the epoch again through `info` before it sends the
/// instance's ids, and once it differs throws a ``CraftError/ProjectReplaced``, which
/// `catch let error as CraftError.ProjectReplaced` catches, having sent none of them.
/// That refusal is how an app learns that the project the instance was opened against is gone: after a
/// replacement its ids can name another project's items, or nothing.
///
/// The check is a request of its own, ahead of the use's, so it refuses a use that begins after a
/// replacement has finished. An open that a replacement overtakes keeps the epoch of the project before
/// it, so its instance refuses every use. The refusal says the old project is gone; it says nothing of
/// where the overtaken open's import went: the import, and the wrapper made around it, may stand in the
/// project that replaced it, and nothing takes them back. Before opening again, an app that cares reads
/// the compositions of the project now open, for the wrapper an earlier open left there. A replacement
/// that runs while a use is under way, between its check and its write, is not refused, and the write
/// reaches the new project: until the engine compares the epoch in the write itself, an app that may
/// replace the project while it uses an instance keeps the two from running at once.
public final class TemplateInstance: Sendable {
    private let engine: EffectsEngine

    /// The layer of the wrapper that holds the template, as `template.open` answered it.
    private let instance: JSONValue

    /// The project's epoch as `info` answered it just before the open was sent: the one value every use
    /// compares, per this type's doc.
    private let openedUnder: JSONValue

    /// The wrapper composition the instance plays in: what a preview or ``EffectsEngine/export(_:to:format:progress:extra:)``
    /// takes as the composition to show or export.
    public let comp: ItemReference

    /// The template's text layers whose font the phone lacks, as the open reported them: the engine
    /// substituted a fallback face for each and says nothing else.
    public let warnings: [JSONValue]

    init(
        engine: EffectsEngine,
        comp: ItemReference,
        instance: JSONValue,
        warnings: [JSONValue],
        openedUnder: JSONValue
    ) {
        self.engine = engine
        self.comp = comp
        self.instance = instance
        self.warnings = warnings
        self.openedUnder = openedUnder
    }

    /// The guard every use passes first: the engine keeps an opened instance only for the life of its
    /// project, and after a replacement the ids it holds can name another project's items, so the
    /// refusal comes before any of them is sent.
    private func projectStands() async throws {
        guard try await projectEpoch(engine) == openedUnder else {
            throw CraftError.ProjectReplaced(detail: replacedProject)
        }
    }

    /// Sets the control `control` to `value`, the way the engine sets a control on the instance. Where the
    /// type doc says a replaced project refuses a use, this throws a ``CraftError/ProjectReplaced``, which
    /// `catch let error as CraftError.ProjectReplaced` catches, and sends nothing.
    public func set(_ control: String, _ value: JSONValue) async throws {
        try await projectStands()
        _ = try await engine.essential.set(layer: instance, control: .name(control), value: value, extra: place)
    }

    /// Sets the media control `control` to the file at `media` through the engine's `template.setMedia`,
    /// which imports the file and points the control at it as a media value given to `template.open` is
    /// applied, and throws its refusal as the engine words it. A replaced project refuses the use the
    /// same way, before the file is ever looked at.
    public func set(_ control: String, media: URL) async throws {
        try await projectStands()
        _ = try await engine.request(
            "template.setMedia",
            given(
                ["layer": instance, "control": .string(control), "path": .string(media.path(percentEncoded: false))],
                over: place
            )
        )
    }

    /// The composition the instance's layer is named in. A layer is named within a composition, and one
    /// left out is read in the session's active one, which the next open, or any call that opens another
    /// composition, changes: an instance named without it would set another card's control, or none.
    private var place: [String: JSONValue] {
        ["comp": comp.jsonValue]
    }
}

/// The `values` key of an open or a render: left out when no control is given a value, as the engine
/// reads a missing key.
private func valuesKey(_ values: [String: JSONValue]) -> JSONValue? {
    values.isEmpty ? nil : .object(values)
}

/// The fields an answer carries, or none when it is not an object: what names a reply by key never
/// refuses the call, and a reply without the name reads as the call not naming it.
private func fields(of reply: JSONValue) -> [String: JSONValue] {
    if case .object(let fields) = reply {
        return fields
    }
    return [:]
}

/// The one read of the project's identity: `info` answers the epoch of the project whose state it
/// reads, and a use of an opened instance compares it with the epoch that instance was opened under.
/// The engine answers it beside every read of the state; an answer that carries none is the engine
/// answering badly, read the way the open reads its own answer.
private func projectEpoch(_ engine: EffectsEngine) async throws -> JSONValue {
    guard case .number(let epoch)? = fields(of: try await engine.request("info", [:]))["projectEpoch"] else {
        throw CraftError.Internal(detail: "`info`: the answer named no project epoch")
    }
    return .number(epoch)
}

/// The sentence every use of an instance whose project was replaced answers with, the one the Kotlin
/// sibling gives too, so an app's user hears it alike on either platform.
private let replacedProject =
    "the project this instance was opened in has been replaced: the ids it holds now name another project's items, or nothing"

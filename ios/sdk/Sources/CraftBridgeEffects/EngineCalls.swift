// The fixed-shape calls of the EffectCraft API. Each one is a thin call into the one method of the
// engine's method table that answers it, made over the UniFFI bindings. A call whose name a generated
// namespace already takes lives as an extension of that namespace instead: see `Templates.swift`.

import CoreVideo
import CraftBridge
import CraftBridgeFFI
import Foundation
import QuartzCore

extension EffectsEngine {
    /// Starts an EffectCraft engine over the app's `folders`, asking for the GPU as `gpu` names it, and
    /// applying `background` to it for as long as it lives: by default the engine gives its GPU up when
    /// the app enters the background and asks for it again on return (see ``BackgroundController``).
    ///
    /// The start proves it can write where the folders point and loads what they hold — fonts, models,
    /// staged files — so it is awaited rather than run on the caller's thread. It does not wait for the GPU, whose
    /// programs a freshly installed app has seconds of compiling to do for: until they are compiled frames and
    /// previews draw on the CPU, `info` says under `gpu` that the GPU is starting, and an export waits for it.
    public static func start(
        folders: Folders,
        gpu: GpuChoice,
        background: BackgroundPolicy = .default
    ) async throws -> EffectsEngine {
        EffectsEngine(engine: try startEffectsEngine(folders: folders, gpu: gpu), background: background)
    }

    /// Runs the command `command` with `params`, as the engine's `exec` answers it, and returns its reply.
    /// The generated namespaces run their commands through this same call; this one is for a command the
    /// namespaces do not cover.
    public func exec(_ command: String, params: JSONValue = [:]) async throws -> JSONValue {
        try await request("exec", ["command": .string(command), "params": params])
    }

    /// Runs the steps in order through the engine's `run`, as `exec` runs one command, and returns the
    /// reply `run` answers the whole run with.
    public func run(_ steps: [(command: String, params: JSONValue)]) async throws -> JSONValue {
        try await run(steps.map { RunStep($0.command, params: $0.params) })
    }

    /// Lists the properties of the layer `layer` of `comp`, the active composition when left out, as the
    /// engine's `props` answers: `flat` asks for the leaf properties rather than the tree, `time` reads
    /// them at a time other than the current one, and `depth` bounds how deep the tree goes.
    public func props(
        layer: ItemReference,
        comp: ItemReference? = nil,
        flat: Bool = false,
        time: Double? = nil,
        depth: Int? = nil
    ) async throws -> JSONValue {
        try await request(
            "props",
            given([
                "layer": layer.jsonValue,
                "comp": comp?.jsonValue,
                "flat": .bool(flat),
                "time": time?.jsonValue,
                "depth": depth.map { .number(Double($0)) },
            ])
        )
    }

    /// Reads the property `path` of the layer `layer` of `comp`, as the engine's `get` answers: the
    /// property as a whole, whose value sits under `value`.
    public func get(
        path: String,
        layer: ItemReference,
        comp: ItemReference? = nil,
        at time: Double? = nil
    ) async throws -> JSONValue {
        try await request(
            "get",
            given([
                "layer": layer.jsonValue,
                "path": .string(path),
                "comp": comp?.jsonValue,
                "time": time?.jsonValue,
            ])
        )
    }

    /// Sets the property `path` of the layer `layer` of `comp` to `value` or to `expression`, as the
    /// engine's `set` answers: the property as the engine reads it now, its new value under `value`.
    public func set(
        _ path: String,
        to value: JSONValue? = nil,
        expression: String? = nil,
        layer: ItemReference,
        comp: ItemReference? = nil,
        at time: Double? = nil
    ) async throws -> JSONValue {
        try await request(
            "set",
            given([
                "layer": layer.jsonValue,
                "path": .string(path),
                "value": value,
                "comp": comp?.jsonValue,
                "time": time?.jsonValue,
                "expression": expression?.jsonValue,
            ])
        )
    }

    /// Renders one frame as `format` and answers its bytes: `comp` defaults to the active composition,
    /// the frame to the current time, and the size to the composition's own, which `maxSide` or `scale`
    /// then bound. The bytes arrive as UniFFI carries them, laid out as `format` names: PNG, or rows of
    /// straight or premultiplied pixels.
    public func frame(
        comp: ItemReference? = nil,
        at time: Double? = nil,
        frame frameNumber: Int? = nil,
        maxSide: Double? = nil,
        scale: Double? = nil,
        transparent: Bool = false,
        format: PixelFormat = .rgba8Straight
    ) async throws -> FrameBytes {
        try await frame(
            params: given([
                "comp": comp?.jsonValue,
                "time": time?.jsonValue,
                "frame": frameNumber.map { .number(Double($0)) },
                "maxSide": maxSide?.jsonValue,
                "scale": scale?.jsonValue,
                "transparent": .bool(transparent),
            ]),
            format: format
        )
    }

    /// Draws the frame of `comp` — the active composition when left out — at `time` — the current time
    /// when left out — into `layer`, the app's own `CAMetalLayer`, straight from the GPU. The layer is
    /// attached the first time, and again whenever the engine let it go, as after the app returned from the
    /// background; naming the same layer on every call costs no attach.
    ///
    /// Show a transparent frame over the app's own views by making the layer non-opaque. Every call it makes
    /// of the engine takes `turn`, as ``PreviewTurn`` says, and the app shows its last frame meanwhile.
    ///
    /// - Throws: ``CraftError/Gpu(detail:)`` when the engine renders on the CPU, has no surface or lost
    ///   its device or surface (the next call draws again, once a resized layer is configured), its
    ///   ``CraftError/gpuRefusal`` saying which, and the errors a `frame` of the same request throws.
    @MainActor
    public func preview(
        _ comp: ItemReference? = nil, into layer: CAMetalLayer, at time: Duration? = nil, turn: PreviewTurn = .inOrder
    ) async throws {
        try await attachedAndPresented(
            presentText(comp, at: time), on: turn, attaching: { try await $0.attach(layer, turn: turn) },
            present: { try await $0.presentWithTurn(params: $1, turn: turn) })
    }

    /// Draws the frame ``preview(_:into:at:turn:)-(_,CAMetalLayer,_,_)`` draws, and answers what the layer did with it:
    /// ``Presented/shown`` when the layer took the frame and queued it for display, ``Presented/skipped`` when it
    /// took none — a layer with no size, one covered, a wait on the platform or for the GPU that gave up — or
    /// when the engine drew no frame at all. The answer is what the layer did with the frame: no word from the
    /// display itself stands behind ``Presented/shown``, and none is waited for. A caller that asks nothing of its
    /// frame calls ``preview(_:into:at:turn:)-(_,CAMetalLayer,_,_)`` and hears what it has always heard. It takes
    /// `turn` as that call does.
    ///
    /// - Throws: what ``preview(_:into:at:turn:)-(_,CAMetalLayer,_,_)`` throws, for the same layer and engine.
    @MainActor
    public func previewShown(
        _ comp: ItemReference? = nil, into layer: CAMetalLayer, at time: Duration? = nil, turn: PreviewTurn = .inOrder
    ) async throws -> Presented {
        try await attachedAndPresented(
            presentText(comp, at: time), on: turn, attaching: { try await $0.attach(layer, turn: turn) },
            present: { try await $0.presentShownWithTurn(params: $1, turn: turn) })
    }

    /// Draws the frame of `comp` — the active composition when left out — at `time` — the current time when
    /// left out — into `buffer`, a `CVPixelBuffer` the app owns, on the GPU, and answers once the GPU has written
    /// it, which is when the app hands the buffer to its compositor: the preview
    /// ``Engine/attachPixelBuffer(_:turn:)`` describes, with the buffer it takes and when the engine lets it go. The
    /// buffer is attached on every call, through the engine's preview target as
    /// ``PreviewTarget/attach(_:turn:)-(CVPixelBuffer,_)`` says, and takes the engine's default preview slot from a
    /// layer, so the next preview into that layer attaches it again. Every call it makes of the engine takes `turn`,
    /// as ``PreviewTurn`` says.
    ///
    /// - Throws: what ``Engine/attachPixelBuffer(_:turn:)`` throws for the buffer, and for the frame what
    ///   ``preview(_:into:at:turn:)-(_,CAMetalLayer,_,_)`` throws, bar a change of size, since a buffer keeps its
    ///   own.
    @MainActor
    public func preview(
        _ comp: ItemReference? = nil, into buffer: CVPixelBuffer, at time: Duration? = nil,
        turn: PreviewTurn = .inOrder
    ) async throws {
        try await previewJSON(params: presentText(comp, at: time), into: buffer, turn: turn)
    }

    /// Draws the frame ``preview(_:into:at:turn:)-(_,CVPixelBuffer,_,_)`` draws into `buffer`, and answers
    /// ``Presented/shown`` once the frame is in the buffer, or ``Presented/skipped`` when the engine drew no frame
    /// at all. It takes `turn` as that call does.
    ///
    /// - Throws: what ``preview(_:into:at:turn:)-(_,CVPixelBuffer,_,_)`` throws, for the same buffer and engine.
    @MainActor
    public func previewShown(
        _ comp: ItemReference? = nil, into buffer: CVPixelBuffer, at time: Duration? = nil,
        turn: PreviewTurn = .inOrder
    ) async throws -> Presented {
        try await previewShownJSON(params: presentText(comp, at: time), into: buffer, turn: turn)
    }

    /// Draws the frame of the engine's `present` request `params`, that request's own keys as JSON text, which
    /// reach the engine exactly as given, into `buffer`: the one door to a buffer preview, which
    /// ``preview(_:into:at:turn:)-(_,CVPixelBuffer,_,_)`` is built on, as ``frame(params:format:)`` is on
    /// ``frameJSON(params:format:)``. An app prefers the typed call. A binding to another language, which
    /// carries the request as JSON text (see ``requestJSON(_:params:)``), hands it the `requestText` that
    /// ``previewRequest(_:at:width:height:turn:)`` answers, whose time reaches the engine as written, where the
    /// typed call rounds its `Duration` to a whole nanosecond. The buffer is attached and the frame drawn as
    /// the typed call does, in the same turn, and every call it makes of the engine takes `turn`, as
    /// ``PreviewTurn`` says.
    ///
    /// - Throws: what ``preview(_:into:at:turn:)-(_,CVPixelBuffer,_,_)`` throws, and
    ///   ``CraftError/InvalidParams(detail:)`` for `params` that is not JSON, which the engine reads and
    ///   refuses as it refuses it of ``frameJSON(params:format:)``.
    @MainActor
    public func previewJSON(params: String, into buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder) async throws {
        try await attachedAndPresented(
            params, on: turn, attaching: { try await $0.attach(buffer, turn: turn) },
            present: { try await $0.presentWithTurn(params: $1, turn: turn) })
    }

    /// Draws the frame ``previewJSON(params:into:turn:)`` draws into `buffer`, and answers ``Presented/shown`` once
    /// the frame is in the buffer, or ``Presented/skipped`` when the engine drew no frame at all: the one door to
    /// ``previewShown(_:into:at:turn:)-(_,CVPixelBuffer,_,_)``, which is built on it. It takes `turn` as that call
    /// does.
    ///
    /// - Throws: what ``previewJSON(params:into:turn:)`` throws, for the same buffer and engine.
    @MainActor
    public func previewShownJSON(
        params: String, into buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder
    ) async throws -> Presented {
        try await attachedAndPresented(
            params, on: turn, attaching: { try await $0.attach(buffer, turn: turn) },
            present: { try await $0.presentShownWithTurn(params: $1, turn: turn) })
    }

    /// Attaches `layer` into a preview slot of its own beside the default slot, which the previews into a layer or
    /// buffer take, and answers the slot, which ``preview(_:into:at:turn:)-(_,PreviewSlot,_,_)`` draws into. It is
    /// attached through the engine's preview target, ``PreviewTarget/attachSlot(_:turn:)-(CAMetalLayer,_)``, in the
    /// turn the ``background`` controller's hand-overs of the GPU take, and keeps that controller alive for as long
    /// as the slot lives, so its presents follow the engine's background policy even once the app has let go of the
    /// engine, as ``PreviewSlot`` says.
    ///
    /// - Throws: what ``Engine/attachMetalLayerSlot(_:turn:)`` throws.
    @MainActor
    public func attachPreviewSlot(_ layer: CAMetalLayer, turn: PreviewTurn = .inOrder) async throws -> PreviewSlot {
        try await previewTarget.attachSlot(.layer(layer), turn: turn, policy: background)
    }

    /// Attaches `buffer` into a preview slot of its own, as ``attachPreviewSlot(_:turn:)-(CAMetalLayer,_)``
    /// attaches a layer, keeping the ``background`` controller alive as that slot does: through
    /// ``PreviewTarget/attachSlot(_:turn:)-(CVPixelBuffer,_)``.
    ///
    /// - Throws: what ``Engine/attachPixelBufferSlot(_:turn:)`` throws.
    @MainActor
    public func attachPreviewSlot(_ buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder) async throws -> PreviewSlot {
        try await previewTarget.attachSlot(.buffer(buffer), turn: turn, policy: background)
    }

    /// Draws the frame of `comp` — the active composition when left out — at `time` — the current time when left
    /// out — into `slot`'s layer or buffer alone, as ``PreviewSlot/present(params:turn:)`` draws, with no attach:
    /// presents into two slots in turn need none between them. The present is a step of the turn of the engine's
    /// preview target, which the ``background`` controller's hand-overs of the GPU take, as ``PreviewSlot`` says,
    /// and of none of the previews into a layer or buffer. The slot is drawn into through this engine, which refuses
    /// a slot another engine attached. Its call of the engine takes `turn`, as ``PreviewTurn`` says, and so does its
    /// wait for the target's turn.
    ///
    /// - Throws: what ``PreviewSlot/present(params:turn:)`` throws, the errors a `frame` of the same request throws,
    ///   and ``CraftError/InvalidParams(detail:)`` for a slot of another engine.
    @MainActor
    public func preview(
        _ comp: ItemReference? = nil, into slot: PreviewSlot, at time: Duration? = nil, turn: PreviewTurn = .inOrder
    ) async throws {
        _ = try await previewShown(comp, into: slot, at: time, turn: turn)
    }

    /// Draws the frame ``preview(_:into:at:turn:)-(_,PreviewSlot,_,_)`` draws, and answers what the slot's layer or
    /// buffer did with it, as ``PreviewSlot/presentShown(params:turn:)`` does.
    ///
    /// - Throws: what ``preview(_:into:at:turn:)-(_,PreviewSlot,_,_)`` throws.
    @MainActor
    public func previewShown(
        _ comp: ItemReference? = nil, into slot: PreviewSlot, at time: Duration? = nil, turn: PreviewTurn = .inOrder
    ) async throws -> Presented {
        try await previewTarget.present(into: slot, params: presentText(comp, at: time), turn: turn)
    }

    /// Attaches a preview's layer or buffer to the engine's preview target through `attach`, and hands the engine
    /// `params`, the request of its present, as one step that no other preview of this engine enters until it
    /// ends: another preview's layer or buffer attached between the two would have this frame drawn into it, and
    /// the answer of a present that asks what became of its frame would be that one's. The step waits for the
    /// previews ahead of it on `turn`, as `Turns.attempt(on:of:_:)` says.
    @MainActor
    private func attachedAndPresented<Answer: Sendable>(
        _ params: String, on turn: PreviewTurn,
        attaching attach: @escaping @MainActor (PreviewTarget) async throws -> Void,
        present: @escaping @MainActor (Engine, String) async throws -> Answer
    ) async throws -> Answer {
        try await previewTurns.attempt(on: turn, of: handle) {
            try await attach(self.previewTarget)
            return try await present(self.handle, params)
        }
    }

    /// Ends the preview: the engine gives its surface up, and the next preview attaches its layer or buffer
    /// afresh. Ending a preview nobody started is not an error. The ending is a step of the same turns as the
    /// previews, so it comes before or after another preview's attach and present, never between them, and it
    /// takes `turn`, as ``PreviewTurn`` says, so it is refused as busy behind a long job as they are.
    ///
    /// - Throws: ``CraftError/Internal(detail:)`` when the engine has been shut down.
    @MainActor
    public func endPreview(turn: PreviewTurn = .inOrder) async throws {
        try await previewTurns.attempt(on: turn, of: handle) { try await self.previewTarget.detach(turn: turn) }
    }

    /// Fits a preview of `comp` — the active composition when left out — at `time` — the current time when
    /// left out — into a box of `width` by `height` pixels, through the engine's `previewRequest`: the
    /// `frame` request that draws it with its own alpha, as large as fits the box and never above the
    /// composition's own pixels, and the composition's pixel size, which sets the size of the texture or
    /// buffer the frame is drawn into. The same composition, time and box give the same answer on Android.
    ///
    /// The request takes `turn`, as each call of the preview it is for does: a frame shown on
    /// ``PreviewTurn/unlessBusy`` asks this on it too, since this one asked in order waits out a long job before the
    /// frame's other calls are made. The answer sizes the buffer only: a present draws the composition as it is when
    /// the present's own turn comes, fitted into the buffer it has.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` naming `width` or `height` when it is below 1,
    ///   ``CraftError/NotFound(detail:)`` when the composition is not there, as `frame` refuses it, and
    ///   ``CraftError/Busy(detail:)`` as ``PreviewTurn`` says.
    public func previewRequest(
        _ comp: ItemReference? = nil,
        at time: Duration? = nil,
        width: Int,
        height: Int,
        turn: PreviewTurn = .inOrder
    ) async throws -> PreviewRequest {
        let params = given([
            "comp": comp?.jsonValue,
            "time": time.map { .number(engineSeconds($0)) },
            "width": .number(Double(width)),
            "height": .number(Double(height)),
        ])
        let answer = try await requestJSONWithTurn("previewRequest", params: params.jsonText(), turn: turn)
        return try PreviewRequest(answer: JSONValue(reply: answer))
    }

    /// The request `preview` makes of the engine's `present`: the fields of a `frame` request, which are
    /// the composition and the time in seconds, each left out when the caller left it out.
    package func presentRequest(comp: ItemReference?, at time: Duration?) -> JSONValue {
        given([
            "comp": comp?.jsonValue,
            "time": time.map { .number(engineSeconds($0)) },
        ])
    }

    /// ``presentRequest(comp:at:)`` as the JSON text a typed preview hands the engine's `present`, written before
    /// the preview takes its turn.
    private func presentText(_ comp: ItemReference?, at time: Duration?) throws -> String {
        try presentRequest(comp: comp, at: time).jsonText()
    }

    /// Starts an export through the engine's `export`, answering the ``ExportJob`` that carries it:
    /// the composition `comp` — the active one when left out — written to `output` as `format`, which is
    /// a word the render queue knows a format by, since the export renders through the queue. Leaving
    /// `format` out takes the word of `output`'s extension. `progress` hears what the export reports;
    /// `extra` carries the request's other fields the way `export` takes them — `start`, `end`, `fps`,
    /// `bitrate`, `hardware`, and the rest — and the engine checks every key. An export whose footage is
    /// missing, or that would leave an effect out because nothing provides it, is refused unless `extra`
    /// says it may go on without, `allowMissing` for the footage and `allowMissingEffects` for the effects.
    /// The export runs under the engine's ``background`` controller, which keeps it out of suspension and
    /// cancels it before the system stops the app.
    public func export(
        _ comp: ItemReference? = nil,
        to output: URL,
        format: RenderQueueCommands.AddFormat? = nil,
        progress: @escaping ProgressHandler = { _, _, _ in },
        extra: [JSONKey: JSONValue] = [:]
    ) async throws -> ExportJob {
        try await job(
            "export", exportRequest(comp: comp, to: output, format: format, extra: extra), progress: progress)
    }

    /// Starts the export exactly as ``export(_:to:format:progress:extra:)`` does, and holds the job from
    /// its first moment: the word that a task of the system holds the app is recorded in the very step
    /// that takes the job into protection, so the expiry of a task of the engine's and the app entering
    /// the background both find the job held, and neither can end an export before it was held. The app
    /// that starts through this door already stands under a task of the system's, and says nothing more;
    /// the plain ``export`` keeps holding from the line its caller says the word on.
    /// ``BackgroundController`` says when each word takes effect.
    public func exportHeld(
        _ comp: ItemReference? = nil,
        to output: URL,
        format: RenderQueueCommands.AddFormat? = nil,
        progress: @escaping ProgressHandler = { _, _, _ in },
        extra: [JSONKey: JSONValue] = [:]
    ) async throws -> ExportJob {
        try await jobHeld(
            "export", exportRequest(comp: comp, to: output, format: format, extra: extra), progress: progress)
    }

    /// Starts `method` of the method table as a job that reports its progress to `progress`, as an export is
    /// started: every plain call of the table that reports progress is made through here, so each is started
    /// alike and handed to the engine's ``background`` controller, which keeps it out of suspension and
    /// cancels it before the system stops the app; the doors that start a job held, ``jobHeld(_:_:progress:)``
    /// and its kin, are built the same way on ``jobJSONHeld(_:params:progress:)``. It is the generic door for
    /// such a method, as ``request(_:_:)`` is for one that answers at once: an app prefers
    /// ``export(_:to:format:progress:extra:)`` and `templates.render`, whose arguments name what the request
    /// takes, and a binding to another language, which carries the method's name and its parameters as JSON,
    /// starts the method at ``jobJSON(_:params:progress:)``, the same door in JSON text. The conformance
    /// tests start the corpus's jobs here too.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` for parameters ``JSONValue/jsonText()`` cannot write, and
    ///   then nothing is started. What the engine refuses the method with is thrown by the job's
    ///   ``ExportJob/result``: for a method that reports no progress, which ``request(_:_:)`` answers and this
    ///   door does not, that is ``CraftError/Unsupported(detail:)``.
    public func job(
        _ method: String,
        _ params: JSONValue,
        progress: @escaping ProgressHandler = { _, _, _ in }
    ) async throws -> ExportJob {
        try await jobJSON(method, params: params.jsonText(), progress: progress)
    }

    /// Starts `method` as a job that is held from its first moment, as
    /// ``exportHeld(_:to:format:progress:extra:)`` starts an export: see ``job(_:_:progress:)`` for the
    /// plain door, and ``BackgroundController`` for when each word of the hold takes effect.
    public func jobHeld(
        _ method: String,
        _ params: JSONValue,
        progress: @escaping ProgressHandler = { _, _, _ in }
    ) async throws -> ExportJob {
        try await jobJSONHeld(method, params: params.jsonText(), progress: progress)
    }

    /// Starts `method` of the method table as a job with its parameters as JSON text, and answers the
    /// ``ExportJob`` that carries it: the one door to a job for a start not yet held, which
    /// ``job(_:_:progress:)`` and every typed call that starts a job plain are built on, so each is
    /// started alike and handed to the engine's ``background`` controller. The parameters reach the
    /// engine exactly as given, unparsed on the Swift side, and the job's answer is read as the engine's
    /// own text through ``ExportJob/resultJSON``, which is why a binding to another language starts its
    /// jobs here (see ``requestJSON(_:params:)`` for what the text keeps that a `JSONValue` does not).
    /// An app prefers the typed calls.
    ///
    /// - Throws: nothing of the parameters: text that is not JSON is read by the engine, which refuses the
    ///   job with ``CraftError/InvalidParams(detail:)`` at ``ExportJob/resultJSON``, as it refuses every
    ///   other failure of the method, such as ``CraftError/Unsupported(detail:)`` for a method that reports
    ///   no progress.
    public func jobJSON(
        _ method: String,
        params: String,
        progress: @escaping ProgressHandler = { _, _, _ in }
    ) async throws -> ExportJob {
        try await startJob(method, params: params, progress: progress, held: false)
    }

    /// Starts `method` as ``jobJSON(_:params:progress:)`` does, and holds the job from its first moment:
    /// the job is handed to ``BackgroundController/protectHeld(_:)``, which says that a task of the system
    /// holds the app in the same main-actor step that takes the job into protection, so the expiry of a
    /// task of the engine's and the app entering the background both find it held. The word is the app's
    /// claim about the task it already runs under, not a request for one: an app not standing under a task
    /// of the system's starts its jobs plain and says ``BackgroundController/systemHeld(_:)`` where it
    /// first holds the app for the job.
    ///
    /// - Throws: as ``jobJSON(_:params:progress:)`` throws, nothing of the parameters and everything of
    ///   the method, at ``ExportJob/resultJSON``.
    public func jobJSONHeld(
        _ method: String,
        params: String,
        progress: @escaping ProgressHandler = { _, _, _ in }
    ) async throws -> ExportJob {
        try await startJob(method, params: params, progress: progress, held: true)
    }

    /// The one path every door to a job funnels through: the job, under way from the moment it is made,
    /// and handed to the engine's ``background`` controller — held from the record itself when `held`
    /// says the app already stands under a task of the system's, plain otherwise. Nothing of the job is
    /// seen between the record and the word, whichever form of the word this door says.
    private func startJob(
        _ method: String,
        params: String,
        progress: @escaping ProgressHandler,
        held: Bool
    ) async throws -> ExportJob {
        let job = ExportJob(engine: handle, method: method, paramsJSON: params, progress: progress)
        if held {
            await background.protectHeld(job)
        } else {
            await background.protect(job)
        }
        return job
    }

    /// The request `export` takes, and `template.render` takes under its `output`: the composition
    /// `comp` when one is named, the file `output`, the word of `format` when one is given, over the
    /// request's other fields in `extra`, which never replace these.
    func exportRequest(
        comp: ItemReference?,
        to output: URL,
        format: RenderQueueCommands.AddFormat?,
        extra: [JSONKey: JSONValue]
    ) -> JSONValue {
        given(
            [
                "comp": comp?.jsonValue,
                "output": .string(output.path(percentEncoded: false)),
                "format": format?.jsonValue,
            ],
            over: extra
        )
    }

    /// Replays the repro `script` through the engine's `replay` and answers the report. The script is
    /// the line-per-step text the desktop's `replay` reads; `keepGoing` runs the whole of it even when
    /// a step fails. A step that fails is no error of the call: the report says so, its `ok` false and
    /// its first failure named, as the desktop's report does. A line this build refuses, such as one that
    /// reads or writes a file outside the engine's folders, is such a step, in the words `exec` refuses it
    /// in: it runs nothing, and the lines before it have run and stay.
    ///
    /// The report's `ok` is the script's verdict on itself, not word that every command ran. A failed or
    /// refused step leaves it `true` when the script allows errors (`allow_errors`), its words then on the
    /// step, and when the line expects one (`expect_error`), which leaves no word of it in the report. An app
    /// that replays a script it did not write reads each step's `error` and looks for `expect_error` in the
    /// script.
    ///
    /// A step whose command could not write a file names it in `unwritten`, each as `{path, error}`, and can be
    /// `ok` all the same: a command that leaves a file out, such as an image of a vector file it converts, says
    /// so in its own answer, which the report does not hold.
    public func replay(_ script: String, keepGoing: Bool = false) async throws -> JSONValue {
        try await request("replay", ["script": .string(script), "keepGoing": .bool(keepGoing)])
    }

    /// Times the render of `comp` through the engine's `timings` and answers the figures: `time` picks
    /// the frame, `scale` the size, `runs` how many passes, `play` how many consecutive frames from
    /// `time` on to time as well, without the layer cache and with it, and `gpu` also times the paths
    /// that ask the GPU. The engine takes `runs` and `play` as whole numbers from 1 to 1000.
    public func timings(
        comp: ItemReference? = nil,
        time: Double? = nil,
        scale: Double? = nil,
        runs: Int? = nil,
        play: Int? = nil,
        gpu: Bool = false
    ) async throws -> JSONValue {
        try await request(
            "timings",
            given([
                "comp": comp?.jsonValue,
                "time": time?.jsonValue,
                "scale": scale?.jsonValue,
                "runs": runs.map { .number(Double($0)) },
                "play": play.map { .number(Double($0)) },
                "gpu": .bool(gpu),
            ])
        )
    }

    /// Answers one `line` of the app's MCP transport with the one line the engine replies with, or nil
    /// for a line that needs no reply.
    public func mcp(_ line: String) async throws -> String? {
        try await handle.mcp(line: line)
    }

    /// What the start made of the files an export left behind when the system killed the app: the files
    /// and folders it deleted, the ones it left untouched because the export never reached them, the ones it
    /// refused because they were not the export's to take, the ones its deleting could not remove, and what
    /// it found of the journals themselves. The start has done all of it by the time the engine is in hand,
    /// so this only tells it back: it answers the same at any time, after the engine has ended too, and
    /// changes nothing (plan §16, D-17).
    ///
    /// - Throws: ``CraftError/Io(detail:)`` for a path the report names that is not valid Unicode, which
    ///   no text can carry.
    public func recovery() throws -> Recovery {
        try handle.recovery()
    }

    /// Ends the engine: it stops once the calls it has accepted are answered, and every call made from here
    /// on throws ``CraftError/Internal(detail:)``, whose words say the engine is closed, bar ``recovery()``,
    /// which answers as it did before. An export still running is stopped as ``ExportJob/cancel()`` stops
    /// one, at its next progress report, so its ``ExportJob/result`` throws ``CraftError/Cancelled``; the
    /// preview's surface goes with the engine's GPU device, so a preview, into a layer or a buffer, or an
    /// ``endPreview(turn:)`` after it throws as the other calls do. The call answers once the engine's thread has
    /// stopped, so an engine started after it over the same folders finds nothing of this one still running.
    /// Shutting down twice is not an error. An app calls it when it is done with the engine.
    ///
    /// - Throws: ``CraftError/Internal(detail:)`` when the engine's session did not end cleanly.
    public func shutDown() async throws {
        try await handle.shutDown()
    }
}

/// `time` in the seconds the engine reads: its nearest whole nanoseconds over a billion, rounded once,
/// which is what Kotlin's `Duration.toDouble(DurationUnit.SECONDS)` makes of the same duration, so a moment
/// reaches the engine as the same seconds from either platform, and as the seconds a `frame` call names it
/// by. Adding the two halves of `components` as doubles rounds twice and misses the nearest double for
/// many durations: `.milliseconds(9)` would be `0.009000000000000001`. A duration past what an `Int64`
/// counts in nanoseconds, some 292 years, is read in whole seconds: no composition runs that long.
private func engineSeconds(_ time: Duration) -> Double {
    let (seconds, attoseconds) = time.components
    // The two halves carry the same sign, so the nearest nanosecond rounds half away from zero.
    let half: Int64 = attoseconds < 0 ? -500_000_000 : 500_000_000
    let (whole, overflowed) = seconds.multipliedReportingOverflow(by: 1_000_000_000)
    let (nanoseconds, carried) = whole.addingReportingOverflow((attoseconds + half) / 1_000_000_000)
    guard !overflowed, !carried else { return Double(seconds) }
    return Double(nanoseconds) / 1e9
}

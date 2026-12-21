// The engine's default preview slot as an app previews into it, and whether the engine still draws there.

import CoreVideo
import CraftBridgeFFI
import QuartzCore

/// How a preview call takes its turn behind a long job the engine runs — an export, a template render, a
/// fill: ``PreviewTurn/inOrder`` waits for it, ``PreviewTurn/unlessBusy`` is refused with
/// ``CraftError/Busy(detail:)`` at the job's next progress report instead, having run nothing, so a layer or
/// buffer attached stays attached. The iOS guide's "When a preview call waits" gives every case.
public typealias PreviewTurn = CraftBridgeFFI.PreviewTurn

/// The layer an app previews an engine into, kept attached, or a pixel buffer the app attached in its place:
/// the owner of the engine's default preview slot. An app that shows several layers or buffers of one engine at
/// once attaches each one beside it into a slot of its own, a ``PreviewSlot``, which the target neither remembers
/// nor attaches again.
///
/// The engine reports whether it holds a preview surface (``Engine/hasPreviewSurface()``), and it
/// drops that surface whenever it gives the GPU up (``Engine/suspendGpu()``) or loses the device,
/// so a layer the app attached before the app went to the background draws nothing after
/// ``Engine/resumeGpu()`` until it is attached again. The target remembers the last layer the app
/// named and ``attach(_:turn:)-(CAMetalLayer,_)`` attaches it only when the engine is not previewing into it
/// already — because it holds no surface, or because the one it held was not this layer — and
/// ``reattach()`` asks for that after the GPU came back, as the ``BackgroundController``'s resume of the GPU
/// does in the same step. An app that previews through a target never attaches a layer twice itself.
///
/// Whatever takes the engine's surface away or gives it back is a step of the target's turn: its attaches,
/// ``reattach()``, its ending, and the ``BackgroundController``'s suspension and resume of the GPU, which it
/// asks of the target rather than of the engine. So nothing lands between an attach and what the target
/// remembers of it. The controller takes the place of its suspension or resume in that turn the moment the
/// system tells it the app leaves or returns, so a preview made after that waits for the hand-over: it is never
/// refused for a GPU about to come back, nor drawn on one about to go.
///
/// A pixel buffer attached through ``attach(_:turn:)-(CVPixelBuffer,_)`` takes the slot from the layer, and the target
/// forgets the layer, so its next layer attach attaches that layer again rather than draw into the buffer, and
/// ``reattach()`` attaches nothing until the app names a layer again: nothing attaches a buffer again after the
/// GPU came back, so the app attaches one itself.
///
/// What the target remembers follows what the engine holds, which the way each attach ends tells. An attach that
/// succeeds remembers the layer it attached, or no layer for a buffer. A refusal says whether the attach ran:
/// ``CraftError/Busy(detail:)`` and ``CraftError/InvalidParams(detail:)`` ran nothing, since the engine refuses a
/// call as busy before it runs it and the boundary refuses a layer or buffer it cannot take before it asks the
/// engine, so the layer remembered before stands. Every other refusal came from an attach the engine ran, which
/// lets go of the surface it held before it makes the new one, or from an engine whose state cannot be known, as
/// ``CraftError/Internal(detail:)`` says of one closed or of a panic once the slot was emptied; so the target
/// remembers what was named, a layer to try again once there is a device to preview on, or no layer for a buffer.
/// What the target remembers is the layer ``reattach()`` and the resume of the GPU attach again. A layer preview
/// does not depend on it, since it names its layer on every call and attaches it whenever the engine holds none:
/// it matters to an app that has a buffer refused and then leaves its layer for the controller to bring back after
/// the background.
///
/// The target holds the layer weakly: the engine holds a retain of its own while attached, and an
/// app's view is what decides how long its layer lives. Its attaches and its ending take turns, each
/// once the one asked for before it has ended, so two previews into two layers at once through the target leave
/// its slot on the layer it remembers, whichever reached it last: two layers shown at once are two slots. One on
/// ``PreviewTurn/unlessBusy`` does not wait out a long job for the steps ahead of it: while they run, it asks the
/// engine a tenth of a second at a time whether a job holds them up, and once one does it is refused as busy, as
/// the engine refuses such a call.
@MainActor
public final class PreviewTarget {
    /// What the target hands the engine to preview into.
    package enum Attachment {
        /// A layer, which ``attach(_:turn:)-(CAMetalLayer,_)`` attaches.
        case layer(CAMetalLayer)
        /// A pixel buffer, which ``attach(_:turn:)-(CVPixelBuffer,_)`` attaches.
        case buffer(CVPixelBuffer)

        /// The layer a target remembers once this holds the slot: the layer itself, and none for a buffer.
        var remembered: CAMetalLayer? {
            if case .layer(let layer) = self { layer } else { nil }
        }

        /// Attaches this layer or buffer to `engine` on `turn`, as the engine's own attach of it does: what a
        /// target does with what it hands over, unless a test stands in for the engine.
        @MainActor
        package func attach(to engine: Engine, turn: PreviewTurn) async throws {
            switch self {
            case .layer(let layer): try await engine.attachMetalLayer(layer, turn: turn)
            case .buffer(let buffer): try await engine.attachPixelBuffer(buffer, turn: turn)
            }
        }
    }

    private let engine: Engine
    private let attachToEngine: @MainActor (Attachment, PreviewTurn) async throws -> Void
    private weak var layer: CAMetalLayer?
    private let turns = Turns()

    /// A target for previews of `engine`.
    public convenience nonisolated init(engine: Engine) {
        self.init(engine: engine) { try await $0.attach(to: engine, turn: $1) }
    }

    /// A target for previews of `engine` that hands each layer or buffer it must attach to `attaching`: a test of
    /// a call that previews through a target, whose engine is a stand-in nothing can be attached to, reads what
    /// the call sends the engine without one, and on which turn.
    package nonisolated init(
        engine: Engine, attaching: @escaping @MainActor (Attachment, PreviewTurn) async throws -> Void
    ) {
        self.engine = engine
        attachToEngine = attaching
    }

    /// Attaches `layer` unless the engine is already previewing into it, which an app calls before
    /// every preview, so a layer the engine lost is attached again and one it holds costs no attach.
    ///
    /// A refused attach leaves the target remembering what the engine holds, as ``PreviewTarget`` says. Every
    /// call it makes of the engine takes `turn`, as ``PreviewTurn`` says, and so does its wait for the target's
    /// turn.
    ///
    /// - Throws: what ``Engine/attachMetalLayer(_:turn:)`` throws.
    public func attach(_ layer: CAMetalLayer, turn: PreviewTurn = .inOrder) async throws {
        try await inTurn(turn) { try await self.attachUnlessHeld(layer, turn: turn) }
    }

    /// Attaches `buffer` in the layer's place, in the turn of the target's attaches and its ending: every later
    /// `present` of the engine draws into the buffer, as ``Engine/attachPixelBuffer(_:turn:)`` says. Once the
    /// buffer holds the slot the target forgets its layer, so its next ``attach(_:turn:)-(CAMetalLayer,_)``
    /// attaches that layer again rather than draw into the buffer. A refused buffer leaves the target remembering
    /// what the engine holds, as ``PreviewTarget`` says. Every call it makes of the engine takes `turn`, as
    /// ``PreviewTurn`` says, and so does its wait for the target's turn.
    ///
    /// The buffer is attached every time it is named, the one the engine holds already included: the target
    /// remembers no buffer, since a pool never hands out the buffer the engine holds, so an app that takes a
    /// free buffer for each frame never names it twice.
    ///
    /// - Throws: what ``Engine/attachPixelBuffer(_:turn:)`` throws.
    public func attach(_ buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder) async throws {
        try await inTurn(turn) { try await self.attached(.buffer(buffer), turn: turn) }
    }

    /// Attaches the last layer the app named again, unless the engine is previewing into it already.
    /// Nothing to attach when no layer was shown, the app has let it go, or a buffer was attached since.
    /// It reads which layer that is in its own turn, so a buffer attach asked for before it and still waiting
    /// for its turn takes the slot and keeps it: a layer read before the turn could be one the target has
    /// forgotten by the time the turn comes. Its calls of the engine wait their turn in order.
    ///
    /// - Throws: what ``Engine/attachMetalLayer(_:turn:)`` throws.
    public func reattach() async throws {
        try await inTurn(.inOrder) { try await self.attachRemembered() }
    }

    /// Takes a place in the target's turn at once, from any thread, for a suspension or a resume of the GPU that
    /// runs later in it.
    package nonisolated func reservePlace() -> Ticket {
        turns.reserve()
    }

    /// Gives the engine's GPU up for the background (``Engine/suspendGpu()``) as a step of the target's turn, in
    /// `place`, or in one taken now. The engine drops its surface with its device.
    ///
    /// - Throws: what ``Engine/suspendGpu()`` throws.
    package func suspendGpu(in place: Ticket? = nil) async throws {
        try await (place ?? reservePlace()).run { try await self.engine.suspendGpu() }
    }

    /// Asks the engine for its GPU again (``Engine/resumeGpu()``) and, once it holds a device, attaches the layer
    /// the target remembers, as ``reattach()`` does, in one step of the target's turn, in `place`, or in one taken
    /// now. Answers the engine's note when it renders on the CPU, which is no failure and leaves nothing to attach a
    /// layer to.
    ///
    /// - Throws: what ``Engine/resumeGpu()`` throws, and what ``Engine/attachMetalLayer(_:turn:)`` throws.
    package func resumeGpu(in place: Ticket? = nil) async throws -> String? {
        try await (place ?? reservePlace()).run {
            let note = try await self.engine.resumeGpu()
            if note == nil { try await self.attachRemembered() }
            return note
        }
    }

    /// Ends the preview: the engine gives its surface up, and the next ``attach(_:turn:)-(CAMetalLayer,_)``
    /// attaches afresh. The ending takes `turn`, as ``PreviewTurn`` says, and so does its wait for the target's
    /// turn.
    ///
    /// - Throws: what ``Engine/detachPreviewWithTurn(turn:)`` throws.
    public func detach(turn: PreviewTurn = .inOrder) async throws {
        try await inTurn(turn) {
            try await self.engine.detachPreviewWithTurn(turn: turn)
            self.layer = nil
        }
    }

    /// Attaches the layer the target remembers, unless the engine previews into it already: nothing when it
    /// remembers none. Run in the target's turn, for the reason ``reattach()`` gives, with its calls of the engine
    /// in order.
    private func attachRemembered() async throws {
        guard let layer else { return }
        try await attachUnlessHeld(layer, turn: .inOrder)
    }

    /// Attaches `layer`, unless the engine holds a surface and that surface is this layer: the step of an attach
    /// of a layer, run in the target's turn, both of whose calls of the engine take `turn`.
    private func attachUnlessHeld(_ layer: CAMetalLayer, turn: PreviewTurn) async throws {
        if try await engine.hasPreviewSurfaceWithTurn(turn: turn), self.layer === layer { return }
        try await attached(.layer(layer), turn: turn)
    }

    /// Attaches `attachment` on `turn` and remembers what the engine then holds, as ``PreviewTarget`` says: the
    /// one step every attach of the target ends in, run in its turn. A refusal is rethrown as it came, and its
    /// kind alone decides what the target remembers.
    private func attached(_ attachment: Attachment, turn: PreviewTurn) async throws {
        do {
            try await attachToEngine(attachment, turn)
        } catch {
            switch error {
            case CraftError.Busy, CraftError.InvalidParams: break
            default: layer = attachment.remembered
            }
            throw error
        }
        layer = attachment.remembered
    }

    /// Runs `step` once the target's steps asked for before it have ended, waiting for them on `turn` as
    /// ``Turns/attempt(on:of:_:)`` says, and answers what it answered or throws what it threw.
    private func inTurn<Answer: Sendable>(
        _ turn: PreviewTurn, _ step: @escaping @MainActor () async throws -> Answer
    ) async throws -> Answer {
        try await turns.attempt(on: turn, of: engine, step)
    }
}

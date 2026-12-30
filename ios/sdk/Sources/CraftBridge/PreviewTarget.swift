// The engine's default preview slot as an app previews into it, and whether the engine still draws there.

import CoreVideo
import CraftBridgeFFI
import QuartzCore

/// How a preview call, or the request that prepares its frame, takes its turn behind a long job the engine runs — an
/// export, a template render, a fill. The documentation of each case, ``PreviewTurn/inOrder`` and
/// ``PreviewTurn/unlessBusy``, says how it waits, and when a call is refused with ``CraftError/Busy(detail:)``. The
/// iOS guide's "When a preview call waits" names the calls that take a turn, and what each waits for.
public typealias PreviewTurn = CraftBridgeFFI.PreviewTurn

/// The layer an app previews an engine into, kept attached, or a pixel buffer the app attached in its place:
/// the owner of the engine's default preview slot. An app that shows several layers or buffers of one engine at
/// once attaches each one beside it into a slot of its own, a ``PreviewSlot``, through
/// ``attachSlot(_:turn:)-(CAMetalLayer,_)``, whose layer or buffer the target neither remembers nor attaches again.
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
/// asks of the target rather than of the engine. The controller takes the place of its suspension or resume in
/// that turn the moment the system tells it the app leaves or returns, so a preview made after that waits for the
/// hand-over: it is never refused for a GPU about to come back, nor drawn on one about to go. The target's attaches
/// into a slot of their own, and the presents of the slots it attached, are steps of the same turn, so the same
/// holds of them.
///
/// The suspension alone waits for none of the steps ahead of it, since one of them may wait behind an export that
/// has yet to take the GPU, and would keep it for the export to take with the app in the background. An attach or a
/// slot's present it passes whose turn had not come is refused for want of a device, and a resume it passes asks for
/// none. Every other step lands whole, before or after an attach and what the target remembers of it, and a
/// suspension that lands between the two changes nothing of that: it takes every surface the engine holds, and the
/// resume, which waits for the attach, attaches the layer the target then remembers.
///
/// A pixel buffer attached through ``attach(_:turn:)-(CVPixelBuffer,_)`` takes the slot from the layer, and the target
/// forgets the layer, so its next layer attach attaches that layer again rather than draw into the buffer, and
/// ``reattach()`` attaches nothing until the app names a layer again: nothing attaches a buffer again after the
/// GPU came back, so the app attaches one itself.
///
/// What the target remembers follows what the engine holds, which the way each attach ends tells. An attach that
/// succeeds remembers the layer it attached, or no layer for a buffer. A refusal says whether the attach ran:
/// ``CraftError/Busy(detail:)`` and ``CraftError/InvalidParams(detail:)`` ran nothing, since the engine refuses a
/// call as busy before it runs it, the boundary refuses a layer or buffer it cannot take before it asks the
/// engine, and the engine refuses one another slot holds before it lets go of the surface the target's slot held,
/// so the layer remembered before stands. Every other refusal came from an attach the engine ran, which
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

        /// Attaches this layer or buffer to `engine` into a slot of its own on `turn`, as the engine's own slot
        /// attach of it does, and answers the native claim that holds the slot: what a target does with what it hands
        /// over into a slot, unless a test stands in for the engine.
        @MainActor
        package func attachSlot(to engine: Engine, turn: PreviewTurn) async throws -> SlotClaim {
            switch self {
            case .layer(let layer): try await engine.slotClaim(of: layer, turn: turn)
            case .buffer(let buffer): try await engine.slotClaim(of: buffer, turn: turn)
            }
        }
    }

    private let engine: Engine
    private let attachToEngine: @MainActor (Attachment, PreviewTurn) async throws -> Void
    private let attachSlotToEngine: @MainActor (Attachment, PreviewTurn) async throws -> SlotClaim
    private weak var layer: CAMetalLayer?
    private let turns = Turns()

    /// A target for previews of `engine`.
    public convenience nonisolated init(engine: Engine) {
        self.init(engine: engine) { try await $0.attach(to: engine, turn: $1) }
    }

    /// A target for previews of `engine` that hands each layer or buffer it must attach to `attaching`, and each it
    /// attaches into a slot of its own to `attachingSlot`, the engine's own slot attach when left out: a test of a
    /// call that previews through a target, whose engine is a stand-in nothing can be attached to, reads what the
    /// call sends the engine without one, and on which turn.
    package nonisolated init(
        engine: Engine, attaching: @escaping @MainActor (Attachment, PreviewTurn) async throws -> Void,
        attachingSlot: (@MainActor (Attachment, PreviewTurn) async throws -> SlotClaim)? = nil
    ) {
        self.engine = engine
        attachToEngine = attaching
        attachSlotToEngine = attachingSlot ?? { try await $0.attachSlot(to: engine, turn: $1) }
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

    /// Attaches `layer` into a ``PreviewSlot`` of its own beside the target's slot, as
    /// ``Engine/attachMetalLayerSlot(_:turn:)`` does, as a step of the target's turn, and answers a slot whose
    /// presents are steps of it too: one asked once the ``BackgroundController`` has heard the app return waits for
    /// the GPU it asks back, as ``PreviewSlot`` says. The slot keeps no controller alive, so it has no background
    /// policy of its own. The target remembers nothing of the slot. Its call of the engine takes `turn`, as
    /// ``PreviewTurn`` says, and so does its wait for the target's turn.
    ///
    /// - Throws: what ``Engine/attachMetalLayerSlot(_:turn:)`` throws.
    public func attachSlot(_ layer: CAMetalLayer, turn: PreviewTurn = .inOrder) async throws -> PreviewSlot {
        try await attachSlot(.layer(layer), turn: turn, policy: nil)
    }

    /// Attaches `buffer` into a ``PreviewSlot`` of its own, as ``attachSlot(_:turn:)-(CAMetalLayer,_)`` attaches a
    /// layer, through ``Engine/attachPixelBufferSlot(_:turn:)``.
    ///
    /// - Throws: what ``Engine/attachPixelBufferSlot(_:turn:)`` throws.
    public func attachSlot(_ buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder) async throws -> PreviewSlot {
        try await attachSlot(.buffer(buffer), turn: turn, policy: nil)
    }

    /// Attaches `attachment` into a ``PreviewSlot`` of its own as a step of the target's turn, as
    /// ``attachSlot(_:turn:)-(CAMetalLayer,_)`` says, and answers a slot that keeps `policy` alive, the controller
    /// that hands this target's GPU over, if any: the one slot attach of the target, which its public attaches and the
    /// effects engine's make.
    ///
    /// - Throws: what ``Engine/attachMetalLayerSlot(_:turn:)`` throws.
    package func attachSlot(
        _ attachment: Attachment, turn: PreviewTurn, policy: BackgroundController?
    ) async throws -> PreviewSlot {
        let claim = try await inTurn(turn) { try await self.attachSlotToEngine(attachment, turn) }
        return try PreviewSlot(engine: engine, claim: claim, target: self, policy: policy)
    }

    /// Draws the frame of the engine's `present` request `params` into `slot`, through this target's engine, as a
    /// step of the target's turn, and answers what the slot's layer or buffer did with it: the one present into a
    /// slot that takes the turn, which a slot the target attached and the effects engine's preview into a slot both
    /// ask. A slot of another engine is refused by this one's. Its call of the engine takes `turn`, as
    /// ``PreviewTurn`` says, and so does its wait for the target's turn.
    ///
    /// - Throws: what ``PreviewSlot/present(params:turn:)`` throws.
    package func present(into slot: PreviewSlot, params: String, turn: PreviewTurn) async throws -> Presented {
        try await inTurn(turn) { try await self.engine.presentInto(handle: slot.handle, params: params, turn: turn) }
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

    /// Has the engine use its GPU no more from this moment (``Engine/retireGpu()``), a render under way included, from
    /// any thread and with no place in any turn: the ``BackgroundController`` says it inside the system's own callback,
    /// before the suspension that has the engine let go of the device.
    package nonisolated func retireGpu() {
        engine.retireGpu()
    }

    /// Gives the engine's GPU up for the background (``Engine/suspendGpu()``) at once, as the step of the target's
    /// turn that every later one waits for, in `place`, or in one taken now, and that waits for none before it, as
    /// ``PreviewTarget`` says. The engine drops its surface with its device.
    ///
    /// - Throws: what ``Engine/suspendGpu()`` throws.
    package func suspendGpu(in place: Ticket? = nil) async throws {
        try await (place ?? reservePlace()).runAhead { try await self.engine.suspendGpu() }
    }

    /// Asks the engine for its GPU again (``Engine/resumeGpu()``) and, once it holds a device, attaches the layer
    /// the target remembers, as ``reattach()`` does, in one step of the target's turn, in `place`, or in one taken
    /// now. Answers the engine's note when it renders on the CPU, which is no failure and leaves nothing to attach a
    /// layer to. An app that has `leftAgain` by the time the turn comes asks for nothing.
    ///
    /// - Throws: what ``Engine/resumeGpu()`` throws, and what ``Engine/attachMetalLayer(_:turn:)`` throws.
    package func resumeGpu(
        in place: Ticket? = nil, unless leftAgain: @MainActor () -> Bool = { false }
    ) async throws -> String? {
        try await (place ?? reservePlace()).run {
            if leftAgain() { return nil }
            let note = try await self.engine.resumeGpu()
            if leftAgain() {
                // The suspension waited for no step, so the engine may have taken it ahead of this resume, and the
                // word before it may have come as the resume was on its way to the engine, which then has a GPU again.
                self.retireGpu()
                try await self.engine.suspendGpu()
            } else if note == nil {
                try await self.attachRemembered()
            }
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

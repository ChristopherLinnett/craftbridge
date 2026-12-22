// A preview slot of an engine beside its default one, as the app holds it: drawn into, asked about and let go
// through its own handle.

import CraftBridgeFFI

/// A preview slot of an engine beside its default slot, holding the layer ``Engine/attachMetalLayerSlot(_:turn:)``
/// or the pixel buffer ``Engine/attachPixelBufferSlot(_:turn:)`` attached into it: the one place what a slot is and
/// how long it holds its surface is said.
///
/// An app that shows several previews of one engine at once attaches each layer or buffer into a slot of its own,
/// keeps the slot, and draws into each through its slot, with no attach between presents into different slots. The
/// default slot, which every call that names no slot acts on and a ``PreviewTarget`` owns, is unaffected by them.
/// A layer or buffer one slot holds is refused by every other slot, the default one included, with
/// ``CraftError/InvalidParams(detail:)`` naming the slot that holds it.
///
/// A slot holds its surface until ``detach(turn:)``, or until the engine gives its GPU up
/// (``Engine/suspendGpu()``), loses its device or is shut down, each of which lets every slot go. A slot let go is
/// empty for good, and no later attach fills it: ``holdsSurface(turn:)`` answers no, a second detach is no error,
/// and a present is refused as the empty default slot's is. The engine asks for a device before a surface (the
/// core's `gpu_refusal::need_surface`), so that refusal's reason is ``GpuRefusal/noSurface`` on an engine with a
/// device and ``GpuRefusal/noDevice`` on one with none: the GPU given up and not yet back, or the engine on the CPU.
/// Once the engine has been shut down, every call of the slot throws ``CraftError/Internal(detail:)``, "engine is
/// closed", as every call after the end does (the core's `Engine::send_slot_call`). To show its layer or buffer
/// again, after ``Engine/resumeGpu()`` above all, which brings no slot back, the app attaches it into a new slot.
///
/// Where a ``BackgroundController`` hands the engine's GPU over, as it does for the effects engine, a slot is
/// attached through the engine's ``PreviewTarget``, with ``PreviewTarget/attachSlot(_:turn:)-(CAMetalLayer,_)``: the
/// attach, and every present of the slot it answers, then take the target's turn, in which the controller takes the
/// place of its suspension or resume the moment it hears the app leave or return. So an attach or a present asked
/// once the app is heard back waits for the GPU the controller asks back, and one asked as the app leaves waits for
/// the suspension and is refused for want of a device, never drawn on the GPU about to go. A slot's detach and
/// holding check send the GPU no work and take no turn. A slot the effects engine attached keeps that engine's
/// controller alive for as long as the slot lives, so its presents follow the background policy even once the app
/// has let go of the effects engine; letting go of every slot and of the engine frees them all.
/// ``Engine/attachMetalLayerSlot(_:turn:)`` and ``Engine/attachPixelBufferSlot(_:turn:)`` take no such turn, nor do
/// the presents of the slot either answers, and a slot either answers, or a target with no controller attaches, has
/// no background policy of its own.
///
/// The engine keeps a retain of its own on the layer or buffer while the slot holds it, so a layer the app lets go
/// of is still held, and drawn on unseen, until its slot lets it go. A slot the app lets go of without a detach
/// detaches itself once it is released, so a slot nobody holds keeps no surface. That detach reaches the engine
/// after the release, but at a moment of its own, waiting as every call does behind a long job: an attach of the
/// same layer or buffer made at once may still find it held, and is refused naming this slot, so an app that
/// attaches it again at once detaches the slot first.
///
/// Each slot costs a surface of its own on the engine's device, a layer's two drawables at its size in pixels, so
/// an app detaches a slot it no longer shows. The presents into every slot run on the engine's one thread in the
/// order they were made, so a present waits behind another slot's as it waits behind any call of the engine, a
/// resized layer's configure among them, as the iOS guide's "When a preview call waits" says.
public final class PreviewSlot: Sendable {
    /// The slot's handle as the engine answered it, which every call of the slot names.
    package let handle: PreviewHandle
    private let engine: Engine
    /// The target whose turn the slot's presents take, the one that attached it, if one did.
    private let target: PreviewTarget?
    /// The controller whose background policy hands the target's GPU over, kept alive for as long as the slot is: it
    /// takes the places the slot's presents wait behind, which it takes only while it lives, so a slot that could
    /// outlive it could draw on a GPU about to go. It holds no slot, so the two hold no cycle.
    private let policy: BackgroundController?

    /// The slot `handle` names, of `engine`, which answered it, attached through `target` when one attached it, under
    /// the background policy of `policy` when one hands that target's GPU over: what an attach into a slot answers.
    package init(
        engine: Engine, handle: PreviewHandle, target: PreviewTarget? = nil, policy: BackgroundController? = nil
    ) {
        self.engine = engine
        self.handle = handle
        self.target = target
        self.policy = policy
    }

    /// Draws the frame of the engine's `present` request `params`, that request's own keys as JSON text, into this
    /// slot's layer or buffer, as ``Engine/present(params:)`` draws into the default slot's, in the turn of the target
    /// that attached the slot, if one did, as ``PreviewSlot`` says. It takes `turn`, as ``PreviewTurn`` says, and so
    /// does its wait for that turn.
    ///
    /// - Throws: what ``Engine/present(params:)`` throws, a ``CraftError/Gpu(detail:)`` for a slot let go among
    ///   them, whose ``CraftError/gpuRefusal`` is ``GpuRefusal/noSurface`` on an engine with a device and
    ///   ``GpuRefusal/noDevice`` on one with none, as ``PreviewSlot`` says.
    @MainActor
    public func present(params: String, turn: PreviewTurn = .inOrder) async throws {
        _ = try await presentShown(params: params, turn: turn)
    }

    /// Draws the frame ``present(params:turn:)`` draws, and answers what the slot's layer or buffer did with it, as
    /// ``Engine/presentShown(params:)`` answers for the default slot's.
    ///
    /// - Throws: what ``present(params:turn:)`` throws.
    @MainActor
    public func presentShown(params: String, turn: PreviewTurn = .inOrder) async throws -> Presented {
        guard let target else { return try await engine.presentInto(handle: handle, params: params, turn: turn) }
        return try await target.present(into: self, params: params, turn: turn)
    }

    /// Lets this slot's layer or buffer go, and leaves every other slot drawing. Detaching a slot already let go is
    /// no error, on an engine that has not ended. It takes `turn`, as ``PreviewTurn`` says.
    ///
    /// - Throws: ``CraftError/Busy(detail:)`` on ``PreviewTurn/unlessBusy`` behind a long job, and
    ///   ``CraftError/Internal(detail:)`` once the engine has been shut down.
    public func detach(turn: PreviewTurn = .inOrder) async throws {
        try await engine.detachPreviewSlot(handle: handle, turn: turn)
    }

    /// Whether the engine still holds this slot's surface: yes from its attach until the slot is let go. It takes
    /// `turn`, as ``PreviewTurn`` says.
    ///
    /// - Throws: what ``detach(turn:)`` throws.
    public func holdsSurface(turn: PreviewTurn = .inOrder) async throws -> Bool {
        try await engine.holdsPreviewSlot(handle: handle, turn: turn)
    }

    deinit {
        // In order, so a long job delays the detach rather than have it refused and the slot kept. Its answer
        // leaves nothing to do: a slot already let go answers no error, an engine that has ended, which let every
        // slot go, refuses it, and nobody is left to hand any other answer to.
        Task { [engine, handle] in try? await engine.detachPreviewSlot(handle: handle, turn: .inOrder) }
    }
}

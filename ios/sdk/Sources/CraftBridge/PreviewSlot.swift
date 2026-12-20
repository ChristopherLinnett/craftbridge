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
/// empty for good: ``holdsSurface(turn:)`` answers no, a present is refused as the empty default slot's is, with
/// ``GpuRefusal/noSurface``, a second detach is no error, and no later attach fills it. To show its layer or buffer
/// again, after ``Engine/resumeGpu()`` above all, which brings no slot back, the app attaches it into a new slot.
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

    /// The slot `handle` names, of `engine`, which answered it: what an attach into a slot answers.
    package init(engine: Engine, handle: PreviewHandle) {
        self.engine = engine
        self.handle = handle
    }

    /// Draws the frame of the engine's `present` request `params`, that request's own keys as JSON text, into this
    /// slot's layer or buffer, as ``Engine/present(params:)`` draws into the default slot's. It takes `turn`, as
    /// ``PreviewTurn`` says.
    ///
    /// - Throws: what ``Engine/present(params:)`` throws, a ``CraftError/Gpu(detail:)`` whose
    ///   ``CraftError/gpuRefusal`` is ``GpuRefusal/noSurface`` meaning the slot was let go.
    public func present(params: String, turn: PreviewTurn = .inOrder) async throws {
        _ = try await presentShown(params: params, turn: turn)
    }

    /// Draws the frame ``present(params:turn:)`` draws, and answers what the slot's layer or buffer did with it, as
    /// ``Engine/presentShown(params:)`` answers for the default slot's.
    ///
    /// - Throws: what ``present(params:turn:)`` throws.
    public func presentShown(params: String, turn: PreviewTurn = .inOrder) async throws -> Presented {
        try await engine.presentInto(handle: handle, params: params, turn: turn)
    }

    /// Lets this slot's layer or buffer go, and leaves every other slot drawing. Detaching a slot already let go is
    /// no error. It takes `turn`, as ``PreviewTurn`` says.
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

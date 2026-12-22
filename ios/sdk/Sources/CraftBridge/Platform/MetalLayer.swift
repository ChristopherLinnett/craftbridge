// The one place a `CAMetalLayer` becomes the integer the engine's attaches take.

import CraftBridgeFFI
import QuartzCore

extension Engine {
    /// Previews into `layer` in the engine's default slot: every later `present` of the engine draws its frame
    /// there, until ``Engine/detachPreview()``, another attach, or ``Engine/suspendGpu()``, which drops the surface
    /// with the device. Attaching replaces the layer the default slot previewed before. After
    /// ``Engine/resumeGpu()`` the app attaches its layer again; ``BackgroundController`` does so for a layer shown
    /// through a ``PreviewTarget``. A layer shown beside it goes into a slot of its own
    /// (``attachMetalLayerSlot(_:turn:)``).
    ///
    /// The engine takes a retain of its own on the layer for as long as it is attached, so the app may
    /// let go of the layer first: the engine keeps it, and every present still draws on it, unseen, until
    /// the preview ends. The parameter is typed `CAMetalLayer` because the engine trusts the class of the
    /// object the address names: a layer of another class would be read as a Metal layer.
    ///
    /// The attach takes `turn`, as ``PreviewTurn`` says.
    ///
    /// - Throws: ``CraftError/Gpu(detail:)`` when the engine holds no device to preview on or the layer
    ///   cannot become a surface, its ``CraftError/gpuRefusal`` saying which,
    ///   ``CraftError/InvalidParams(detail:)`` for a layer another slot of the engine holds, naming that slot,
    ///   and ``CraftError/Unsupported(detail:)`` off Apple platforms.
    @MainActor
    public func attachMetalLayer(_ layer: CAMetalLayer, turn: PreviewTurn = .inOrder) async throws {
        try await withUnretainedAddress(of: layer) {
            try await CraftBridgeFFI.attachMetalLayerWithTurn(engine: self, layer: $0, turn: turn)
        }
    }

    /// Previews into `layer` in a ``PreviewSlot`` of its own beside the default slot, and answers the slot, which
    /// draws there until it lets the layer go, as ``PreviewSlot`` says. The layer is passed and held as
    /// ``attachMetalLayer(_:turn:)`` passes and holds it, and refused as that call refuses it, the default slot's
    /// own layer included, and a refused attach makes no slot. Neither it nor the slot's presents take a turn of a
    /// ``PreviewTarget``, which a ``BackgroundController``'s hand-overs of the GPU take: where one hands the GPU over,
    /// a layer is attached through the target's ``PreviewTarget/attachSlot(_:turn:)-(CAMetalLayer,_)``. The slot has
    /// no background policy of its own.
    ///
    /// - Throws: what ``attachMetalLayer(_:turn:)`` throws.
    @MainActor
    public func attachMetalLayerSlot(_ layer: CAMetalLayer, turn: PreviewTurn = .inOrder) async throws -> PreviewSlot {
        try PreviewSlot(engine: self, claim: try await slotClaim(of: layer, turn: turn))
    }

    /// Attaches `layer` into a slot of its own, as ``attachMetalLayerSlot(_:turn:)`` says, and answers the native
    /// claim that holds the slot: the one attach of a layer into a slot, which the engine's own call and a
    /// ``PreviewTarget``'s each make the slot's one ``PreviewSlot`` of. The claim is made here, before the call, and
    /// held whatever the call does: from the moment the engine fills it, it is the slot's owner, so no way the call
    /// ends leaves the slot without one, and a refused attach leaves it holding nothing.
    @MainActor
    package func slotClaim(of layer: CAMetalLayer, turn: PreviewTurn) async throws -> SlotClaim {
        let claim = SlotClaim()
        try await withUnretainedAddress(of: layer) {
            try await CraftBridgeFFI.attachMetalLayerSlot(engine: self, layer: $0, turn: turn, into: claim)
        }
        return claim
    }
}

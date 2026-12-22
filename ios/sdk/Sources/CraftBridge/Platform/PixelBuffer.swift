// The one place a `CVPixelBuffer` becomes the integer the engine's attaches take.

import CoreVideo
import CraftBridgeFFI

extension Engine {
    /// Previews into `buffer`, a `CVPixelBuffer` the app owns, in the engine's default slot: every later `present`
    /// of the engine draws its frame into the buffer's memory on the GPU — fitted and centred as on a layer,
    /// premultiplied, between transparent bars — and answers once the GPU has written it, which is when the app
    /// hands the buffer to its compositor. The buffer stays the target until ``Engine/detachPreview()``, another
    /// attach, or ``Engine/suspendGpu()``, which lets it go with the device. Nothing attaches a buffer again after
    /// ``Engine/resumeGpu()``: the app attaches one itself.
    ///
    /// The buffer is `kCVPixelFormatType_32BGRA` over an IOSurface, as Core Video makes one asked for
    /// `kCVPixelBufferIOSurfacePropertiesKey`. The engine takes a retain of its own on it for as long as it is
    /// the target, and gives it back once the GPU has finished with it, so the app may let go of the buffer
    /// first. The next present writes into the buffer, so the app attaches one its compositor is not reading.
    ///
    /// The default slot has one owner. An app that previews through a ``PreviewTarget`` attaches its buffer
    /// through the target, which then knows a buffer holds the slot: attached here beside the target, the buffer
    /// would take the slot the target believes its layer holds, and the target's next preview of that layer
    /// would draw into the buffer. A buffer shown beside the target's layer goes into a slot of its own
    /// (``attachPixelBufferSlot(_:turn:)``).
    ///
    /// The attach takes `turn`, as ``PreviewTurn`` says.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` naming what a buffer lacks that is refused before the
    ///   engine is asked — another format, or no IOSurface — or naming the slot that holds a buffer over the same
    ///   IOSurface, and ``CraftError/Gpu(detail:)`` when the engine holds no device to preview on, its
    ///   ``CraftError/gpuRefusal`` ``GpuRefusal/noDevice``, or when the engine's device cannot draw into the
    ///   buffer — a side longer than it draws, or rows Metal cannot address — ``GpuRefusal/surfaceRefused``,
    ///   naming why.
    @MainActor
    public func attachPixelBuffer(_ buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder) async throws {
        try await withUnretainedAddress(of: buffer) {
            try await CraftBridgeFFI.attachPixelBufferWithTurn(engine: self, buffer: $0, turn: turn)
        }
    }

    /// Previews into `buffer` in a ``PreviewSlot`` of its own beside the default slot, and answers the slot, which
    /// draws there until it lets the buffer go, as ``PreviewSlot`` says. The buffer is passed and held as
    /// ``attachPixelBuffer(_:turn:)`` passes and holds it, and refused as that call refuses it, the default slot's
    /// own buffer included, and a refused attach makes no slot. Like ``attachMetalLayerSlot(_:turn:)``'s, neither it
    /// nor the slot's presents take a turn of a ``PreviewTarget``: where a ``BackgroundController`` hands the GPU
    /// over, a buffer is attached through the target's ``PreviewTarget/attachSlot(_:turn:)-(CVPixelBuffer,_)``. The
    /// slot has no background policy of its own.
    ///
    /// - Throws: what ``attachPixelBuffer(_:turn:)`` throws.
    @MainActor
    public func attachPixelBufferSlot(
        _ buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder
    ) async throws -> PreviewSlot {
        try PreviewSlot(engine: self, claim: try await slotClaim(of: buffer, turn: turn))
    }

    /// Attaches `buffer` into a slot of its own and answers the native claim that holds the slot, as
    /// ``slotClaim(of:turn:)-(CAMetalLayer,_)`` does for a layer.
    @MainActor
    package func slotClaim(of buffer: CVPixelBuffer, turn: PreviewTurn) async throws -> SlotClaim {
        let claim = SlotClaim()
        try await withUnretainedAddress(of: buffer) {
            try await CraftBridgeFFI.attachPixelBufferSlot(engine: self, buffer: $0, turn: turn, into: claim)
        }
        return claim
    }
}

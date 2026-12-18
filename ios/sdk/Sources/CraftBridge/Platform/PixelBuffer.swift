// The one place a `CVPixelBuffer` becomes the integer the engine's attach takes.

import CoreVideo
import CraftBridgeFFI

extension Engine {
    /// Previews into `buffer`, a `CVPixelBuffer` the app owns: every later `present` of the engine draws its
    /// frame into the buffer's memory on the GPU — fitted and centred as on a layer, premultiplied, between
    /// transparent bars — and answers once the GPU has written it, which is when the app hands the buffer to its
    /// compositor. The buffer stays the target until ``Engine/detachPreview()``, another attach, or
    /// ``Engine/suspendGpu()``, which lets it go with the device. Nothing attaches a buffer again after
    /// ``Engine/resumeGpu()``: the app attaches one itself.
    ///
    /// The buffer is `kCVPixelFormatType_32BGRA` over an IOSurface, as Core Video makes one asked for
    /// `kCVPixelBufferIOSurfacePropertiesKey`. The engine takes a retain of its own on it for as long as it is
    /// the target, and gives it back once the GPU has finished with it, so the app may let go of the buffer
    /// first. The next present writes into the buffer, so the app attaches one its compositor is not reading.
    ///
    /// The engine has one preview slot. An app that previews through a ``PreviewTarget`` attaches its buffer
    /// through the target, which then knows a buffer holds the slot: attached here beside the target, the buffer
    /// would take the slot the target believes its layer holds, and the target's next preview of that layer
    /// would draw into the buffer.
    ///
    /// The attach takes `turn`, as ``PreviewTurn`` says.
    ///
    /// - Throws: ``CraftError/InvalidParams(detail:)`` naming what a buffer lacks that is refused before the
    ///   engine is asked — another format, or no IOSurface — and ``CraftError/Gpu(detail:)`` when the engine
    ///   holds no device to preview on, its ``CraftError/gpuRefusal`` ``GpuRefusal/noDevice``, or when the
    ///   engine's device cannot draw into the buffer — a side longer than it draws, or rows Metal cannot
    ///   address — ``GpuRefusal/surfaceRefused``, naming why.
    @MainActor
    public func attachPixelBuffer(_ buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder) async throws {
        try await withUnretainedAddress(of: buffer) {
            try await CraftBridgeFFI.attachPixelBufferWithTurn(engine: self, buffer: $0, turn: turn)
        }
    }
}

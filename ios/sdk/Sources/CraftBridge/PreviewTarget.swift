// The engine's one preview slot as an app previews into it, and whether the engine still draws there.

import CoreVideo
import CraftBridgeFFI
import QuartzCore

/// The layer an app previews an engine into, kept attached, or a pixel buffer the app attached in its place:
/// the owner of the engine's one preview slot.
///
/// The engine reports whether it holds a preview surface (``Engine/hasPreviewSurface()``), and it
/// drops that surface whenever it gives the GPU up (``Engine/suspendGpu()``) or loses the device,
/// so a layer the app attached before the app went to the background draws nothing after
/// ``Engine/resumeGpu()`` until it is attached again. The target remembers the last layer the app
/// named and ``attach(_:)-(CAMetalLayer)`` attaches it only when the engine is not previewing into it already —
/// because it holds no surface, or because the one it held was not this layer — and
/// ``reattach()`` is how the controller asks for that after the GPU came back. An app that previews
/// through a target never attaches a layer twice itself.
///
/// A pixel buffer attached through ``attach(_:)-(CVPixelBuffer)`` takes the slot from the layer, and the target
/// forgets the layer, so its next layer attach attaches that layer again rather than draw into the buffer, and
/// ``reattach()`` attaches nothing until the app names a layer again: nothing attaches a buffer again after the
/// GPU came back, so the app attaches one itself.
///
/// The target holds the layer weakly: the engine holds a retain of its own while attached, and an
/// app's view is what decides how long its layer lives. Its attaches and its ending take turns, each
/// once the one asked for before it has ended, so two previews into two layers at once leave the engine
/// on the layer the target remembers, whichever reached it last.
@MainActor
public final class PreviewTarget {
    /// What the target hands the engine to preview into.
    package enum Attachment {
        /// A layer, which ``attach(_:)-(CAMetalLayer)`` attaches.
        case layer(CAMetalLayer)
        /// A pixel buffer, which ``attach(_:)-(CVPixelBuffer)`` attaches.
        case buffer(CVPixelBuffer)

        /// Attaches this layer or buffer to `engine` as the engine's own attach of it does: what a target does
        /// with what it hands over, unless a test stands in for the engine.
        @MainActor
        package func attach(to engine: Engine) async throws {
            switch self {
            case .layer(let layer): try await engine.attachMetalLayer(layer)
            case .buffer(let buffer): try await engine.attachPixelBuffer(buffer)
            }
        }
    }

    private let engine: Engine
    private let attachToEngine: @MainActor (Attachment) async throws -> Void
    private weak var layer: CAMetalLayer?
    private let turns = Turns()

    /// A target for previews of `engine`.
    public convenience nonisolated init(engine: Engine) {
        self.init(engine: engine) { try await $0.attach(to: engine) }
    }

    /// A target for previews of `engine` that hands each layer or buffer it must attach to `attaching`: a test of
    /// a call that previews through a target, whose engine is a stand-in nothing can be attached to, reads what
    /// the call sends the engine without one.
    package nonisolated init(engine: Engine, attaching: @escaping @MainActor (Attachment) async throws -> Void) {
        self.engine = engine
        attachToEngine = attaching
    }

    /// Attaches `layer` unless the engine is already previewing into it, which an app calls before
    /// every preview, so a layer the engine lost is attached again and one it holds costs no attach.
    ///
    /// A layer whose attach failed is remembered all the same, so ``reattach()`` can try it again
    /// once there is a device to preview on.
    ///
    /// - Throws: what ``Engine/attachMetalLayer(_:)`` throws.
    public func attach(_ layer: CAMetalLayer) async throws {
        try await inTurn { try await self.attachUnlessHeld(layer) }
    }

    /// Attaches `buffer` in the layer's place, in the turn of the target's attaches and its ending: every later
    /// `present` of the engine draws into the buffer, as ``Engine/attachPixelBuffer(_:)`` says. The target
    /// forgets its layer before it asks, so whatever the attach answers, its next
    /// ``attach(_:)-(CAMetalLayer)`` attaches that layer again rather than draw into the buffer.
    ///
    /// The buffer is attached every time it is named, the one the engine holds already included: the target
    /// remembers no buffer, since a pool never hands out the buffer the engine holds, so an app that takes a
    /// free buffer for each frame never names it twice.
    ///
    /// - Throws: what ``Engine/attachPixelBuffer(_:)`` throws.
    public func attach(_ buffer: CVPixelBuffer) async throws {
        try await inTurn {
            self.layer = nil
            try await self.attachToEngine(.buffer(buffer))
        }
    }

    /// Attaches the last layer the app named again, unless the engine is previewing into it already.
    /// Nothing to attach when no layer was shown, the app has let it go, or a buffer was attached since.
    /// It reads which layer that is in its own turn, so a buffer attach asked for before it and still waiting
    /// for its turn takes the slot and keeps it: a layer read before the turn could be one the target has
    /// forgotten by the time the turn comes.
    ///
    /// - Throws: what ``Engine/attachMetalLayer(_:)`` throws.
    public func reattach() async throws {
        try await inTurn {
            guard let layer = self.layer else { return }
            try await self.attachUnlessHeld(layer)
        }
    }

    /// Ends the preview: the engine gives its surface up, and the next ``attach(_:)-(CAMetalLayer)`` attaches
    /// afresh.
    ///
    /// - Throws: what ``Engine/detachPreview()`` throws.
    public func detach() async throws {
        try await inTurn {
            try await self.engine.detachPreview()
            self.layer = nil
        }
    }

    /// Attaches `layer` and remembers it, unless the engine holds a surface and that surface is this layer:
    /// the step of an attach of a layer, run in the target's turn.
    private func attachUnlessHeld(_ layer: CAMetalLayer) async throws {
        if try await engine.hasPreviewSurface(), self.layer === layer { return }
        self.layer = layer
        try await attachToEngine(.layer(layer))
    }

    /// Runs `step` once the target's attaches and ending asked for before it have ended, and throws what
    /// it threw.
    private func inTurn(_ step: @escaping @MainActor () async throws -> Void) async throws {
        try await turns.attempt(step)
    }
}

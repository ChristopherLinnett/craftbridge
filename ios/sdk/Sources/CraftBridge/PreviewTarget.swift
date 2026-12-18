// The engine's one preview slot as an app previews into it, and whether the engine still draws there.

import CoreVideo
import CraftBridgeFFI
import QuartzCore

/// How a preview call takes its turn behind a long job the engine runs — an export, a template render, a
/// fill: ``PreviewTurn/inOrder`` waits for it, ``PreviewTurn/unlessBusy`` is refused with
/// ``CraftError/Busy(detail:)`` at the job's next progress report instead, having run nothing, so a layer
/// attached stays attached. The iOS guide's "When a preview call waits" gives every case.
public typealias PreviewTurn = CraftBridgeFFI.PreviewTurn

/// The layer an app previews an engine into, kept attached, or a pixel buffer the app attached in its place:
/// the owner of the engine's one preview slot.
///
/// The engine reports whether it holds a preview surface (``Engine/hasPreviewSurface()``), and it
/// drops that surface whenever it gives the GPU up (``Engine/suspendGpu()``) or loses the device,
/// so a layer the app attached before the app went to the background draws nothing after
/// ``Engine/resumeGpu()`` until it is attached again. The target remembers the last layer the app
/// named and ``attach(_:turn:)-(CAMetalLayer,PreviewTurn)`` attaches it only when the engine is not
/// previewing into it already — because it holds no surface, or because the one it held was not this layer — and
/// ``reattach()`` is how the controller asks for that after the GPU came back. An app that previews
/// through a target never attaches a layer twice itself.
///
/// A pixel buffer attached through ``attach(_:turn:)-(CVPixelBuffer,PreviewTurn)`` takes the slot from the layer,
/// and the target forgets the layer, so its next layer attach attaches that layer again rather than draw into the
/// buffer, and ``reattach()`` attaches nothing until the app names a layer again: nothing attaches a buffer again
/// after the GPU came back, so the app attaches one itself.
///
/// The target holds the layer weakly: the engine holds a retain of its own while attached, and an
/// app's view is what decides how long its layer lives. Its attaches and its ending take turns, each
/// once the one asked for before it has ended, so two previews into two layers at once leave the engine
/// on the layer the target remembers, whichever reached it last.
@MainActor
public final class PreviewTarget {
    private let engine: Engine
    private let attachLayer: @MainActor (CAMetalLayer, PreviewTurn) async throws -> Void
    private weak var layer: CAMetalLayer?
    private let turns = Turns()

    /// A target for previews of `engine`.
    public convenience nonisolated init(engine: Engine) {
        self.init(engine: engine) { try await engine.attachMetalLayer($0, turn: $1) }
    }

    /// A target for previews of `engine` that hands a layer it must attach to `attaching`: a test of a call
    /// that previews through a target, whose engine is a stand-in no layer can be attached to, reads what
    /// the call sends the engine without one.
    package nonisolated init(
        engine: Engine, attaching: @escaping @MainActor (CAMetalLayer, PreviewTurn) async throws -> Void
    ) {
        self.engine = engine
        attachLayer = attaching
    }

    /// Attaches `layer` unless the engine is already previewing into it, which an app calls before
    /// every preview, so a layer the engine lost is attached again and one it holds costs no attach.
    ///
    /// A layer whose attach failed is remembered all the same, so ``reattach()`` can try it again
    /// once there is a device to preview on; one refused as busy ran nothing, so the layer remembered
    /// before stands. Both calls it makes of the engine take `turn`, as ``PreviewTurn`` says.
    ///
    /// - Throws: what ``Engine/attachMetalLayer(_:turn:)`` throws.
    public func attach(_ layer: CAMetalLayer, turn: PreviewTurn = .inOrder) async throws {
        try await inTurn { try await self.attachUnlessHeld(layer, turn: turn) }
    }

    /// Attaches `buffer` in the layer's place, in the turn of the target's attaches and its ending: every later
    /// `present` of the engine draws into the buffer, as ``Engine/attachPixelBuffer(_:turn:)`` says. The target
    /// forgets its layer before it asks, so whatever the attach answers but busy, its next
    /// ``attach(_:turn:)-(CAMetalLayer,PreviewTurn)`` attaches that layer again rather than draw into the buffer; one
    /// refused as busy ran nothing, so the layer remembered before stands. The attach takes `turn`, as
    /// ``PreviewTurn`` says.
    ///
    /// - Throws: what ``Engine/attachPixelBuffer(_:turn:)`` throws.
    public func attach(_ buffer: CVPixelBuffer, turn: PreviewTurn = .inOrder) async throws {
        try await inTurn {
            try await self.remembering(nil) { try await self.engine.attachPixelBuffer(buffer, turn: turn) }
        }
    }

    /// Attaches the last layer the app named again, unless the engine is previewing into it already.
    /// Nothing to attach when no layer was shown, the app has let it go, or a buffer was attached since.
    /// It reads which layer that is in its own turn, so a buffer attach asked for before it and still waiting
    /// for its turn takes the slot and keeps it: a layer read before the turn could be one the target has
    /// forgotten by the time the turn comes.
    ///
    /// - Throws: what ``Engine/attachMetalLayer(_:turn:)`` throws.
    public func reattach() async throws {
        try await inTurn {
            guard let layer = self.layer else { return }
            try await self.attachUnlessHeld(layer, turn: .inOrder)
        }
    }

    /// Ends the preview: the engine gives its surface up, and the next ``attach(_:turn:)-(CAMetalLayer,PreviewTurn)``
    /// attaches afresh. The ending takes `turn`, as ``PreviewTurn`` says.
    ///
    /// - Throws: what ``Engine/detachPreviewWithTurn(turn:)`` throws.
    public func detach(turn: PreviewTurn = .inOrder) async throws {
        try await inTurn {
            try await self.engine.detachPreviewWithTurn(turn: turn)
            self.layer = nil
        }
    }

    /// Attaches `layer` and remembers it, unless the engine holds a surface and that surface is this layer:
    /// the step of an attach of a layer, run in the target's turn, both of whose calls take `turn`.
    private func attachUnlessHeld(_ layer: CAMetalLayer, turn: PreviewTurn) async throws {
        if try await engine.hasPreviewSurfaceWithTurn(turn: turn), self.layer === layer { return }
        try await remembering(layer) { try await self.attachLayer(layer, turn) }
    }

    /// Remembers `layer`, or no layer for a buffer, and runs `attach`: an attach refused as busy ran nothing, so
    /// the engine still holds what it held and the layer remembered before is put back.
    private func remembering(_ layer: CAMetalLayer?, while attach: () async throws -> Void) async throws {
        let remembered = self.layer
        self.layer = layer
        do {
            try await attach()
        } catch {
            if case .Busy? = error as? CraftError { self.layer = remembered }
            throw error
        }
    }

    /// Runs `step` once the target's attaches and ending asked for before it have ended, and throws what
    /// it threw.
    private func inTurn(_ step: @escaping @MainActor () async throws -> Void) async throws {
        try await turns.attempt(step)
    }
}

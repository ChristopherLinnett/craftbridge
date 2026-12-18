// A preview into a `CVPixelBuffer` the app owns, on the simulator's real Metal device: the frame is in the
// buffer's memory, premultiplied and fitted between clear bars, by the time the call that draws it answers, made
// through the core engine or the effects engine, and a buffer the engine cannot draw into, or an engine with no
// device to draw with, is refused in the core's own words.

import CoreVideo
import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import Metal
import Testing

/// The containers of this suite's engines, removed when the suite ends.
private let bufferFolders = "pixelbuffer"

/// What an attach of a buffer that is not 32BGRA answers, in the boundary's words, for a buffer whose format
/// Core Video answers as `format`.
private func notBGRA(_ format: OSType) -> CraftError {
    CraftError.InvalidParams(
        detail: "the pixel buffer is in format 0x\(String(format: "%08x", format)), not kCVPixelFormatType_32BGRA, "
            + "the one the preview draws")
}

/// How a test has the engine draw its frame into a buffer: the core engine's buffer attached through its target
/// and presented, or the effects engine's preview into the buffer, the plain one or the one that asks what became
/// of its frame.
enum BufferPreview: Sendable, CaseIterable {
    case attachedAndPresented, preview, previewShown

    /// Draws `engine`'s frame into `buffer` this way, through `target`, the owner of the engine's preview slot, and
    /// answers once the call that draws it has.
    @MainActor
    func draw(_ engine: Engine, into buffer: CVPixelBuffer, through target: PreviewTarget) async throws {
        switch self {
        case .attachedAndPresented:
            try await target.attach(buffer)
            try await engine.present(params: "{}")
        case .preview, .previewShown:
            let effects = EffectsEngine(engine: engine, host: FakeHost(), previewTarget: target)
            if self == .preview {
                try await effects.preview(into: buffer)
            } else {
                let answer = try await effects.previewShown(into: buffer)
                #expect(answer == .shown, "the frame the buffer holds was answered as not shown")
            }
        }
    }
}

@Suite(Removing(name: bufferFolders)) @MainActor struct PixelBufferPreviewTests {
    /// A composition 16 by 8, clear but for a half-transparent solid 8 by 4 in its middle, is drawn into a buffer
    /// 16 by 13 that holds 9 in every byte, each way a test has the engine draw into a buffer. Read through the
    /// buffer's own memory as soon as the call that draws it answers, with no wait of the test's own, rows 2 to 9
    /// are the engine's premultiplied frame of the same moment, byte for byte, where the core's `fit` places a
    /// picture 16 by 8 in 16 by 13 — two rows above it and three below, since bars that cannot be equal differ by
    /// a row — and every byte of those bars is 0, written clear rather than left as the buffer held it.
    @Test(arguments: BufferPreview.allCases)
    func aBufferOfAnotherAspectHoldsThePremultipliedFrameBetweenClearBarsOnceThePresentAnswers(
        _ drawing: BufferPreview
    ) async throws {
        let engine = try startEffectsEngine(folders: .isolated(bufferFolders), gpu: .preferred)
        try await engine.veil("Holes", width: 16, height: 8, color: "#c84d21", opacity: 50, solid: (8, 4))
        let frame = try await engine.frame(params: #"{"transparent":true}"#, format: .bgra8Premultiplied)
        let pixels = [UInt8](frame.data)
        let alphas = stride(from: 3, to: pixels.count, by: 4).map { pixels[$0] }
        try #require(frame.width == 16 && frame.height == 8, "the frame is the composition's own size")
        try #require(
            alphas.contains(0) && alphas.contains { $0 > 0 && $0 < 255 },
            "the composition has clear and soft pixels to show: \(alphas)")
        let buffer = try pixelBuffer(width: 16, height: 13)
        try await drawing.draw(engine, into: buffer, through: PreviewTarget(engine: engine))
        let row = 16 * 4
        let clear = { (rows: Int) in [UInt8](repeating: 0, count: rows * row) }
        #expect(bytes(of: buffer) == clear(2) + pixels + clear(3), "the buffer holds another picture")
        try await engine.shutDown()
    }

    /// An engine on the CPU has no device to draw into a buffer with, and refuses the attach in the core's words,
    /// as it refuses a layer's, with the reason that says so.
    @Test func anEngineOnTheCpuRefusesTheAttach() async throws {
        let engine = try startEffectsEngine(folders: .isolated(bufferFolders), gpu: .cpuOnly)
        let buffer = try pixelBuffer(width: 16, height: 13)
        let refused = await #expect(throws: CraftError.Gpu(detail: "there is no device to preview on")) {
            try await engine.attachPixelBuffer(buffer)
        }
        #expect(refused?.gpuRefusal == .noDevice)
        try await engine.shutDown()
    }

    /// A buffer the engine cannot draw into is refused naming what it lacks, on an engine that then attaches a
    /// buffer it can: a 32ARGB buffer, one with no IOSurface for the GPU to draw into, and a Metal texture of the
    /// texture cache, which Swift types as a `CVPixelBuffer` too, since the two are one type there, and which Core
    /// Video answers as no format at all.
    @Test func aBufferTheEngineCannotDrawIntoIsRefusedNamingWhatItLacks() async throws {
        let engine = try startEffectsEngine(folders: .isolated(bufferFolders), gpu: .preferred)
        let noSurface = CraftError.InvalidParams(
            detail: "the pixel buffer has no IOSurface for the GPU to draw into: make it with "
                + "kCVPixelBufferIOSurfacePropertiesKey")
        let refused: [(CVPixelBuffer, CraftError)] = [
            (
                try pixelBuffer(width: 16, height: 13, format: kCVPixelFormatType_32ARGB),
                notBGRA(kCVPixelFormatType_32ARGB)
            ),
            (try pixelBuffer(width: 16, height: 13, surface: false), noSurface),
            (try metalTexture(over: try pixelBuffer(width: 16, height: 13)), notBGRA(0)),
        ]
        for (buffer, refusal) in refused {
            await #expect(throws: refusal) { try await engine.attachPixelBuffer(buffer) }
        }
        try await engine.attachPixelBuffer(try pixelBuffer(width: 16, height: 13))
        try await engine.shutDown()
    }

    /// The engine trusts the object behind the address to be a Core Video buffer, so the call takes a
    /// `CVPixelBuffer` and nothing wider, beside its turn: the type of the method is pinned, since no call site
    /// could show a wider one.
    @Test func theCallTakesACVPixelBufferAndNothingWider() {
        let expected = (@Sendable (Engine) -> @MainActor @Sendable (CVPixelBuffer, PreviewTurn) async throws -> Void)
            .self
        #expect(type(of: Engine.attachPixelBuffer) == expected)
    }
}

/// The Metal texture the texture cache makes over `buffer`, held as the `CVMetalTexture` it is.
private func metalTexture(over buffer: CVPixelBuffer) throws -> CVMetalTexture {
    let device = try #require(MTLCreateSystemDefaultDevice())
    var cache: CVMetalTextureCache?
    CVMetalTextureCacheCreate(kCFAllocatorDefault, nil, device, nil, &cache)
    var texture: CVMetalTexture?
    let width = CVPixelBufferGetWidth(buffer)
    let height = CVPixelBufferGetHeight(buffer)
    CVMetalTextureCacheCreateTextureFromImage(
        kCFAllocatorDefault, try #require(cache), buffer, nil, .bgra8Unorm, width, height, 0, &texture)
    return try #require(texture)
}

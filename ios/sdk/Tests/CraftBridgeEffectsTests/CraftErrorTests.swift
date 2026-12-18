import CraftBridge
import Foundation
import Testing

@Suite struct CraftErrorTests {
    /// Each case reads in the words the core gives it, through `errorDescription` and through the
    /// `localizedDescription` an app shows for any error it caught.
    @Test func eachCaseReadsInTheCoresOwnWords() {
        let blur = #"no effect "Gausian Blur""#
        let words: [(CraftError, String)] = [
            (.InvalidParams(detail: "comp.new: unknown parameter(s) widht"), "comp.new: unknown parameter(s) widht"),
            (
                .CommandFailed(command: "effect.apply", detail: blur, step: 3),
                #"effect.apply: no effect "Gausian Blur" (step 3)"#
            ),
            (
                .CommandFailed(command: "effect.apply", detail: blur, step: nil),
                #"effect.apply: no effect "Gausian Blur""#
            ),
            (.NotFound(detail: ##"no layer "#9" in "Birthday Card""##), ##"no layer "#9" in "Birthday Card""##),
            (
                .Unsupported(detail: "external effect helpers are not available on iOS"),
                "external effect helpers are not available on iOS"
            ),
            (.Cancelled, "cancelled"),
            (
                .Io(detail: "cannot write /Card.ecproj: No space left on device"),
                "cannot write /Card.ecproj: No space left on device"
            ),
            (.Gpu(detail: "no Metal adapter"), "no Metal adapter"),
            (.Internal(detail: "engine is closed"), "engine is closed"),
            (.Busy(detail: "the engine is running `export`"), "the engine is running `export`"),
        ]
        for (error, expected) in words {
            #expect(error.errorDescription == expected)
            #expect((error as any Error).localizedDescription == expected)
        }
    }

    /// Each `Gpu` refusal reads the reason the core reads in its words, one of the six Kotlin's `GpuRefusal`
    /// holds too, words the core does not know read `deviceError`, and every other case reads none.
    @Test func eachGpuRefusalReadsTheReasonInItsWords() {
        let refusals: [(String, GpuRefusal)] = [
            (
                "the preview surface changed size or format; it is configured again, so the next frame draws",
                .surfaceChanged
            ),
            ("the preview surface was lost; attach a new surface to preview again", .surfaceLost),
            ("no surface", .noSurface),
            ("there is no device to preview on", .noDevice),
            ("the preview surface does not offer Fifo, only [Mailbox]", .surfaceRefused),
            ("no Metal adapter", .deviceError),
        ]
        for (words, reason) in refusals {
            #expect(CraftError.Gpu(detail: words).gpuRefusal == reason, "\(words)")
        }
        #expect(Set(refusals.map { named($0.1) }).count == 6, "the six reasons are six")
        #expect(CraftError.NotFound(detail: "no surface").gpuRefusal == nil)
    }
}

/// A reason's name, from a `switch` with no `default`: a seventh reason, or one fewer, stops it compiling.
private func named(_ reason: GpuRefusal) -> String {
    switch reason {
    case .surfaceChanged: "surfaceChanged"
    case .surfaceLost: "surfaceLost"
    case .noSurface: "noSurface"
    case .noDevice: "noDevice"
    case .surfaceRefused: "surfaceRefused"
    case .deviceError: "deviceError"
    }
}

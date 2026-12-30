// Previews asked for as fast as they are answered, as a playing preview or a finger on a scrub bar asks for them: on
// a phone the frames the GPU has not finished would use up the app's memory, and the system would end the app. So a
// test here that fails may end the run with it, and the suite runs only when a device run's filter is exactly its
// name (`tools/ios-device-test.sh --swift -- --filter RealAppPreviewPaceTests`). Each test prints what its previews
// took on one line.

import CraftBridge
import CraftBridgeEffects
import Foundation
import QuartzCore
import Testing
import UIKit
import os

/// The name a device run asks for to run this suite: the suite's own, so the two cannot part.
private let paceSuite = String(describing: RealAppPreviewPaceTests.self)

/// A view whose own layer is the one the engine previews into, as an app's is.
private final class PreviewView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
}

/// One run of previews: the composition's size, whether its layer is on the screen or has no size, and what becomes
/// of each frame.
private struct Run: CustomTestStringConvertible {
    let width: Int
    let height: Int
    let onScreen: Bool
    var testDescription: String { "\(width) by \(height), \(onScreen ? "on the screen" : "into a layer with no size")" }
}

/// The previews of a run.
private let previews = 300

/// The least of the app's memory that may be left after any of them, in bytes.
private let leastLeft = 1 << 30

@Suite(.serialized) @MainActor struct RealAppPreviewPaceTests {
    @Test(
        .needsTheDeviceRunner(askedFor: paceSuite),
        arguments: [
            Run(width: 3840, height: 2160, onScreen: true),
            Run(width: 3840, height: 2160, onScreen: false),
            Run(width: 1920, height: 1080, onScreen: true),
        ])
    private func previewsAskedForAsFastAsTheyAreAnsweredLeaveTheAppItsMemory(_ run: Run) async throws {
        let (engine, folder, shutDown) = try await startedEngine(gpu: .preferred)
        defer { removeRunFolder(folder) }
        try await engine.moving("Moving", width: run.width, height: run.height)
        let window = try #require(UIApplication.shared.delegate?.window ?? nil)
        let root = try #require(window.rootViewController?.view)
        // As wide as the screen, and as many pixels as the composition.
        let points = CGSize(
            width: root.bounds.width, height: root.bounds.width * CGFloat(run.height) / CGFloat(run.width))
        let view = PreviewView(frame: CGRect(origin: CGPoint(x: 0, y: 120), size: run.onScreen ? points : .zero))
        let layer = try #require(view.layer as? CAMetalLayer)
        layer.contentsScale = CGFloat(run.width) / points.width
        root.addSubview(view)
        defer { view.removeFromSuperview() }

        let clock = ContinuousClock()
        let before = os_proc_available_memory()
        var (least, took, answers) = (before, [Double](), [Presented]())
        for frame in 0..<previews {
            let asked = clock.now
            answers.append(try await engine.previewShown("Moving", into: layer, at: .milliseconds(100 * (frame % 40))))
            took.append(asked.duration(to: clock.now) / .milliseconds(1))
            least = min(least, os_proc_available_memory())
        }
        try await engine.endPreview()
        try await shutDown()

        print(
            "\(run.testDescription): \(previews) previews, the middle one \(Baseline.median(of: took).rounded()) ms, "
                + "\((took.reduce(0, +) / Double(previews)).rounded()) ms each; "
                + "\(before >> 20) MiB left before, \(least >> 20) MiB at the least")
        fflush(stdout)
        #expect(answers.allSatisfy { $0 == (run.onScreen ? .shown : .skipped) }, "what became of the frames")
        #expect(least >= leastLeft, "the previews left the app \(least >> 20) MiB")
    }
}

extension EffectsEngine {
    /// Makes a composition of which no two frames in four seconds, ten a second, are the same, so that each preview
    /// renders: a solid that turns under one whose blur grows.
    fileprivate func moving(_ name: String, width: Int, height: Int) async throws {
        let comp = JSONValue.string(name)
        func grows(_ path: String, of layer: String, from first: Double, to last: Double) -> [(
            command: String, params: JSONValue
        )] {
            [(0, first), (4, last)].map { time, value in
                (
                    command: "prop.addKey",
                    params: [
                        "comp": comp, "layer": .string(layer), "path": .string(path), "time": .number(time),
                        "value": .number(value),
                    ]
                )
            }
        }
        func solid(_ layer: String, _ color: String, _ part: Int) -> (command: String, params: JSONValue) {
            (
                command: "layer.newSolid",
                params: [
                    "comp": comp, "name": .string(layer), "color": .string(color),
                    "width": .number(Double(width / part)), "height": .number(Double(height / part)),
                ]
            )
        }
        _ = try await run(
            [
                (
                    command: "comp.new",
                    params: [
                        "name": comp, "width": .number(Double(width)), "height": .number(Double(height)), "duration": 4,
                        "frameRate": 10,
                    ]
                ),
                solid("Turning", "#2040ff", 1),
                (
                    command: "prop.set",
                    params: ["comp": comp, "layer": "Turning", "path": "transform/opacity", "value": 60]
                ),
                solid("Blurred", "#ff8040", 2),
                (
                    command: "effect.apply",
                    params: ["comp": comp, "layers": ["Blurred"], "effect": "ec.blur.gaussian"]
                ),
            ] + grows("transform/rotation", of: "Turning", from: 0, to: 20)
                + grows("effects/#1/blurriness", of: "Blurred", from: 10, to: 60))
    }
}

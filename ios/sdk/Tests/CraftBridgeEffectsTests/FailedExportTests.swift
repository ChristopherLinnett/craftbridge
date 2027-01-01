// A failed or stopped export leaves no output but the renders that finished: a file at an output path always
// means a finished render. The export fails part way, as it is to move the pictures it rendered to their outputs, over
// the engine's real exporter, and what is left at the output is only what stood there before, and the
// movie of an item of its queue that finished before the one that failed or was stopped.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing
import os

/// The picture of the sequence the export cannot replace: an earlier one stands at its name, which another writer
/// changes while the export renders. The export looks at every output before it moves a picture, so it moves none.
private let blockedPicture = "frame_00150.png"

/// What the other writer puts at ``blockedPicture``, which a failed export must leave as it was.
private let othersPicture = Data("another writer's picture".utf8)

/// Another writer, which changes `picture` once an export reads the file at `lut`, a pipe this makes. An export that
/// reads a pipe waits there for its writer, so the picture changes after the export began and before it ends,
/// however quickly it renders. An export that never reads it leaves the picture as it is.
private struct OtherWriter {
    private let pipe: String
    private let writes = DispatchGroup()

    init(changing picture: URL, onceAnExportReads lut: URL) throws {
        let pipe = lut.path(percentEncoded: false)
        try #require(mkfifo(pipe, 0o600) == 0, "no pipe could be made at \(pipe): \(String(cString: strerror(errno)))")
        self.pipe = pipe
        writes.enter()
        Thread.detachNewThread { [writes] in
            let writer = open(pipe, O_WRONLY)
            try? othersPicture.write(to: picture)
            // The pipe goes before its reader goes on, so a second look at it finds no file, rather than a pipe nobody
            // writes to, which would hold the export for ever.
            unlink(pipe)
            close(writer)
            writes.leave()
        }
    }

    /// Ends it, whether an export came to it or not, and returns once it has ended.
    func end() {
        // A writer that still waits goes on once anybody reads. One that went on has taken the pipe away, or is about to.
        let reader = open(pipe, O_RDONLY | O_NONBLOCK)
        writes.wait()
        if reader >= 0 { close(reader) }
    }
}

/// The scene a failing export renders: ten pictures a second for twenty seconds, and the folder `into` holding the
/// earlier file at ``blockedPicture``, which another writer changes half way through the sequence.
private struct Failing {
    let into: URL
    let blocked: URL
    private let writer: OtherWriter?

    /// The scene on `engine`. A scene that is not `blocking` has a sequence of `seconds` seconds, which
    /// never fails, so a stop has time to reach it. A `blocking` one shows, in the picture at ten seconds alone, a
    /// layer whose effect reads a file, which is how the other writer knows that the sequence is being rendered: a
    /// movie of the first second never reads it. The picture is the same without that file.
    init(on engine: EffectsEngine, in container: URL, seconds: Int = 20, blocking: Bool = true) async throws {
        _ = try await engine.run([
            (
                command: "comp.new",
                params: [
                    "name": "Failing", "width": 1280, "height": 720, "duration": .number(Double(seconds)),
                    "frameRate": 10,
                ]
            )
        ])
        into = container.appending(path: "failing", directoryHint: .isDirectory)
        blocked = into.appending(path: blockedPicture)
        try FileManager.default.createDirectory(at: into, withIntermediateDirectories: true)
        if blocking {
            try Data("an earlier picture".utf8).write(to: blocked)
            let lut = container.appending(path: "look.cube")
            _ = try await engine.run([
                (command: "layer.newSolid", params: ["name": "Look", "color": "#808080"]),
                (command: "layer.timing", params: ["layers": ["Look"], "in": 10, "out": 10.1]),
                (command: "effect.apply", params: ["layers": ["Look"], "effect": "Apply Color LUT"]),
                (
                    command: "prop.set",
                    params: [
                        "layer": "Look", "path": "effects/#1/lut", "value": .string(lut.path(percentEncoded: false)),
                    ]
                ),
            ])
            writer = try OtherWriter(changing: blocked, onceAnExportReads: lut)
        } else {
            writer = nil
        }
    }

    /// Ends the other writer, before the folder goes that it writes in.
    func end() {
        writer?.end()
    }

    /// The names in the folder now.
    var names: [String] {
        (try? FileManager.default.contentsOfDirectory(atPath: into.path(percentEncoded: false))) ?? []
    }

    /// Whether a picture of the sequence is being rendered.
    var isRendering: Bool {
        rendering(in: into).contains { $0.lastPathComponent.hasPrefix("frame_") }
    }

    /// Queues a movie of one second, then the sequence the render cannot finish.
    func queueMovieThenSequence(on engine: EffectsEngine) async throws -> URL {
        let movie = into.appending(path: "first.mp4")
        _ = try await engine.run([
            (
                command: "renderQueue.add",
                params: [
                    "format": "h264", "output": .string(movie.path(percentEncoded: false)), "end": 1,
                    "resolution": "quarter",
                ]
            ),
            (
                command: "renderQueue.add",
                params: [
                    "format": "png", "output": .string(into.appending(path: "frame.png").path(percentEncoded: false)),
                    "resolution": "half",
                ]
            ),
        ])
        return movie
    }
}

extension Trait where Self == ConditionTrait {
    /// A test that limits the whole process, in the size of its files or in the threads its renders share, which
    /// every test running beside it would feel: it runs only where asked for, alone (`CRAFTBRIDGE_WHOLE_PROCESS` in
    /// the test's environment, which `xcodebuild test` passes on only as `TEST_RUNNER_CRAFTBRIDGE_WHOLE_PROCESS`,
    /// with `-only-testing` naming it). The gate's `swift_test` stage runs exactly such a run of every test
    /// carrying this, after the suite of the same destination: `cargo xtask swift-whole-process` reads which tests
    /// carry it from these sources, so a test given the trait joins the gate with no second list to keep.
    static var limitsTheWholeProcess: Self {
        enabled(
            if: ProcessInfo.processInfo.environment["CRAFTBRIDGE_WHOLE_PROCESS"] != nil,
            "only a run asked for, with nothing beside it, limits the whole process")
    }
}

/// Runs `body` under a limit of `bytes` on the size of any file this process writes, and puts the limit and
/// the handling of its signal back however `body` ends, so no test after it inherits either.
@MainActor
private func underFileSizeLimit<T>(of bytes: rlim_t, _ body: () async throws -> T) async rethrows -> T {
    var before = rlimit()
    getrlimit(RLIMIT_FSIZE, &before)
    // The write that crosses the limit raises a signal that would end the process; ignored, it fails.
    let handling = signal(SIGXFSZ, SIG_IGN)
    var limit = rlimit(rlim_cur: bytes, rlim_max: before.rlim_max)
    setrlimit(RLIMIT_FSIZE, &limit)
    defer {
        setrlimit(RLIMIT_FSIZE, &before)
        signal(SIGXFSZ, handling)
    }
    return try await body()
}

@Suite(.serialized) @MainActor struct FailedExportTests {
    @Test
    func anExportThatFailsPartWayLeavesNothingButWhatWasAlreadyThere() async throws {
        let (engine, container, shutDown) = try await startedEngine()
        defer { removeRunFolder(container) }
        let failing = try await Failing(on: engine, in: container)
        defer { failing.end() }
        let export = try await engine.export(to: failing.into.appending(path: "frame.png"), format: .png)
        let ending = try await Ending(export)

        guard case .CommandFailed? = ending.failure else {
            Issue.record("the render's own failure was expected at the blocked picture, not \(ending)")
            try await shutDown()
            return
        }
        #expect(failing.names == [blockedPicture], "the failed export left a file of its own: \(failing.names)")
        #expect(try Data(contentsOf: failing.blocked) == othersPicture, "the other writer's file changed")
        #expect(
            try await engine.request("info", [:]).value(at: "/engine") == "effectcraft",
            "the engine answers after the failed export")
        try await shutDown()
    }

    /// A queue that fails at its second item keeps the movie of the first, which the queue reports as done
    /// at that path, and leaves none of the sequence the second began.
    @Test
    func aQueueThatFailsKeepsTheMovieOfTheItemThatFinished() async throws {
        let (engine, container, shutDown) = try await startedEngine()
        defer { removeRunFolder(container) }
        let failing = try await Failing(on: engine, in: container)
        defer { failing.end() }
        let movie = try await failing.queueMovieThenSequence(on: engine)

        let export = try await engine.job("export", ["queue": true])
        let ending = try await Ending(export)

        guard case .CommandFailed? = ending.failure else {
            Issue.record("the render's own failure was expected at the blocked picture, not \(ending)")
            try await shutDown()
            return
        }
        #expect(
            failing.names.sorted() == ["first.mp4", blockedPicture],
            "a failed queue lost the movie that finished, or left a file of the item that failed: \(failing.names)")
        #expect(
            try Data(contentsOf: movie).count > 0, "the finished item's movie is empty")
        #expect(try Data(contentsOf: failing.blocked) == othersPicture, "the other writer's file changed")
        try await shutDown()
    }

    /// A queue stopped while its second item renders keeps the movie of the first and leaves none of the
    /// second's pictures, and the caller hears `Cancelled`.
    @Test
    func aQueueThatIsStoppedKeepsTheMovieOfTheItemThatFinished() async throws {
        let (engine, container, shutDown) = try await startedEngine()
        defer { removeRunFolder(container) }
        let failing = try await Failing(on: engine, in: container, seconds: 600, blocking: false)
        let movie = try await failing.queueMovieThenSequence(on: engine)

        let running = OSAllocatedUnfairLock<ExportJob?>(initialState: nil)
        let job = try await engine.job(
            "export", ["queue": true],
            progress: { _, _, _ in
                if failing.isRendering {
                    running.withLock { $0 }?.cancel()
                }
            })
        running.withLock { $0 = job }
        let ending = try await Ending(job)

        guard case .Cancelled? = ending.failure else {
            Issue.record("the stop was expected to answer Cancelled, not \(ending)")
            try await shutDown()
            return
        }
        #expect(
            failing.names == ["first.mp4"],
            "a stopped queue lost the movie that finished, or left a file of the item it stopped: \(failing.names)")
        #expect(try Data(contentsOf: movie).count > 0, "the finished item's movie is empty")
        try await shutDown()
    }

    /// A movie the disk stops part way, by a limit on the size of a file the process may write, which makes
    /// the write that crosses it fail as a full disk does: the render fails after it wrote part of the
    /// movie, and nothing is left at its path.
    ///
    /// What the movie shows is what takes it past the limit: colour noise over the whole frame, new in every
    /// picture, which no encoder can foresee from the pixels beside it or the picture before. Of a movie that
    /// stands still an encoder may make less than any limit, and nothing would stop it.
    @Test(.limitsTheWholeProcess)
    func aMovieTheDiskStopsPartWayLeavesNoFile() async throws {
        let (engine, container, shutDown) = try await startedEngine()
        defer { removeRunFolder(container) }
        _ = try await engine.run([
            (
                command: "comp.new",
                params: ["name": "Stopped", "width": 1280, "height": 720, "duration": 20, "frameRate": 10]
            ),
            (command: "layer.newSolid", params: ["name": "Noise", "color": "#808080"]),
            (command: "effect.apply", params: ["layers": ["Noise"], "effect": "Noise"]),
            (command: "prop.set", params: ["layer": "Noise", "path": "effects/#1/amount", "value": 100]),
        ])
        let movie = container.appending(path: "stopped.mp4")
        // Room for several pictures, so some are written whole before the one that crosses it, and still a small
        // part of the movie.
        let limit = 4 * 1024 * 1024
        let written = OSAllocatedUnfairLock(initialState: 0)
        let ending = try await underFileSizeLimit(of: rlim_t(limit)) {
            let job = try await engine.export(
                to: movie, format: .h264,
                progress: { _, _, _ in
                    let growing = rendering(in: container).first { $0.lastPathComponent == movie.lastPathComponent }
                    let size = (try? growing?.resourceValues(forKeys: [.fileSizeKey]))?.fileSize ?? 0
                    written.withLock { $0 = max($0, size) }
                },
                extra: ["hardware": true])
            return try await Ending(job)
        }
        let encoding = try await Encoding(of: engine)
        print("movie stopped: \(encoding), wrote \(written.withLock { $0 }) bytes, ended \(ending)")
        try await shutDown()

        guard let failure = ending.failure else {
            let size = try movie.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
            Issue.record(
                "the whole movie, \(size) bytes, fitted under the limit of \(limit), so nothing stopped it: \(encoding)"
            )
            return
        }
        #expect(
            "\(failure)".contains(String(cString: strerror(EFBIG))),
            "the movie failed, and not at the write that crossed the limit: \(failure)")
        #expect(written.withLock { $0 } > 0, "the render had written nothing before it failed, so it proves nothing")
        #expect(
            !FileManager.default.fileExists(atPath: movie.path(percentEncoded: false)),
            "the failed export left its movie")
    }
}

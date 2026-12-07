// The export, run as CraftBridge's background recipe for iOS says (plan §25).
//
// iOS 26 and later: the export starts from the user's tap inside a `BGContinuedProcessingTask`, to which it
// reports its progress; the system shows that progress and lets the export run on when the app leaves the
// foreground. iOS 17 to 25: the export continues for the short time iOS grants a backgrounded app, which
// `EffectsEngine.background` takes with a background task of its own for every export. Either way, when the
// system stops the app the engine's journal removes the half-written movie at the next start, and `Studio`
// offers to export again.

import BackgroundTasks
import CraftBridge
import CraftBridgeEffects
import Foundation

/// The system's own task for the export, as far as the export needs it: somewhere to report progress to, a
/// way to hear that the system wants the time back, and a way to say the work has ended.
@MainActor
protocol ExportTask {
    /// Tells the system how far the export has come.
    func report(done: UInt64, total: UInt64)
    /// Runs `handler` when the system is about to take the export's time away — because its time ran out,
    /// or because the user stopped the task in its Live Activity: a continued processing task brings both
    /// through this one callback, which cannot tell them apart, so the handler stops the export each time.
    func onExpiry(_ handler: @escaping @Sendable () -> Void)
    /// Tells the system the work has ended, well or not.
    func end(success: Bool)
}

/// Runs an export under the system's background grace.
@MainActor
enum ExportRecipe {
    #if DEBUG
        /// Whether the last export ran inside the system's continued processing task, which the spine reports.
        private(set) static var lastRanUnderSystemTask = false
    #endif
    /// The attempt of the export that is starting or running, and nil between exports.
    private static var current: Attempt?
    /// The stop word of the export starting or running now, held on that attempt alone: the stop
    /// `cancel()` asks reaches the export that is current, and never one that ended before.
    private static var stopAsked: Bool {
        get { current?.stopAsked ?? false }
        set { current?.stopAsked = newValue }
    }
    /// The job of that same attempt, once the engine has taken it.
    private static var running: ExportJob? { current?.job }
    /// The system's task for the export that is running, which its progress is reported to.
    private static var systemTask: (any ExportTask)?

    /// One run of the export, made before the system is asked for its task: it holds that run's stop
    /// words and its job once the engine has taken it, so a stop — the system's expiry or the UI's —
    /// reaches the run it belongs to and no other.
    @MainActor
    private final class Attempt {
        /// Whether this run was asked to stop before its job began: the tap can come while the export
        /// waits for the system's task, or for the engine to take the job.
        var stopAsked = false
        /// Whether the system took its task back from this run before there was a job to stop it on:
        /// the handler can come at any moment, and one installed after a taking-back is never called
        /// for the task, so the handler only remembers a taking-back that finds no job, and the lines
        /// after the export answers then do, for the job that is here, what the handler would have
        /// done for a live one.
        var revoked = false
        /// This run's job, once the engine has taken it, and nil until then.
        var job: ExportJob?
        /// Whether this run has answered, well or not: a handler that arrives after its own run ended
        /// does nothing, and finds no later run to stop in its place.
        var ended = false
    }

    /// Registers the launch handler of the iOS 26 task, which must happen before the app finishes launching.
    static func registerBackgroundTask() {
        if #available(iOS 26.0, *) {
            ContinuedExportTask.register()
        }
    }

    /// Exports `comp` to `movie` as H.264 on the hardware encoder where the phone has one, calling `progress`
    /// with the fraction of the frames made. The export runs inside the system's continued processing task
    /// when the phone has them (iOS 26 and later) and otherwise under the engine's own background task.
    static func run(
        engine: EffectsEngine,
        comp: ItemReference,
        to movie: URL,
        progress: @escaping @MainActor (Double) -> Void
    ) async throws {
        let attempt = Attempt()
        current = attempt
        defer {
            attempt.ended = true
            if current === attempt { current = nil }
        }
        let task = await beginTask(title: "Exporting the card")
        systemTask = task
        #if DEBUG
            lastRanUnderSystemTask = task != nil
        #endif
        defer { systemTask = nil }
        // The system can take its task back at any moment, the export's own start included, and a handler
        // installed after a taking-back is never called for that task: so the handler goes on before the
        // export is started. It hops to the main actor and acts on the attempt it holds and on no other:
        // while that attempt's run is live it stops its job, or remembers the taking-back while no job is
        // here to stop it on; a callback that comes after its own run has answered does nothing, whatever
        // exports have come since.
        task?.onExpiry {
            Task { @MainActor in
                guard !attempt.ended else { return }
                guard let job = attempt.job else {
                    attempt.revoked = true
                    return
                }
                job.cancel()
                engine.background.systemHeldNoLonger(job)
            }
        }
        let job: ExportJob
        do {
            if attempt.stopAsked { throw CraftError.Cancelled }
            job = try await engine.export(
                comp, to: movie, format: .h264,
                progress: { done, total, _ in
                    Task { @MainActor in
                        systemTask?.report(done: done, total: total)
                        if total > 0 { progress(Double(done) / Double(total)) }
                    }
                },
                extra: ["hardware": true])
        } catch {
            task?.end(success: false)
            throw error
        }
        attempt.job = job
        if attempt.stopAsked || attempt.revoked {
            // Asked to stop while it was starting, or the system took its task back before there was a
            // job to stop it on: stop it now, and say the hold is gone — what the handler does for a live
            // job — so the engine's own task, where the system grants one, keeps the app running while
            // the cancelled export winds down.
            job.cancel()
            engine.background.systemHeldNoLonger(job)
        } else if task != nil {
            // The system's task holds the app for this export, and the engine's own task is a bystander.
            engine.background.systemHeld(job)
        }
        do {
            _ = try await job.result
            task?.end(success: true)
        } catch {
            task?.end(success: false)
            throw error
        }
    }

    /// Cancels the export that is running, or the one still starting; the engine stops a running one at its
    /// next progress report.
    static func cancel() {
        stopAsked = true
        running?.cancel()
    }

    /// The system's task for this export, or nil when the phone has none: before iOS 26, or when the system
    /// refuses to start one, which leaves the export to run under the engine's own background task.
    private static func beginTask(title: String) async -> (any ExportTask)? {
        if #available(iOS 26.0, *) {
            return await ContinuedExportTask.begin(title: title)
        }
        return nil
    }
}

/// The iOS 26 continued processing task of one export.
@available(iOS 26.0, *)
@MainActor
final class ContinuedExportTask: ExportTask {
    private static var waiting: CheckedContinuation<ContinuedExportTask?, Never>?
    /// Which wait is the current one, so a wait's timeout never ends the wait of a later export.
    private static var waits = 0

    private let task: BGContinuedProcessingTask

    private init(_ task: BGContinuedProcessingTask) {
        self.task = task
    }

    /// The identifier the app's Info.plist permits: the bundle's own, with the task's name.
    private static var identifier: String {
        (Bundle.main.bundleIdentifier ?? "") + ".export"
    }

    /// Registers the handler the system calls once it has started a task the app submitted.
    static func register() {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { started in
            MainActor.assumeIsolated {
                guard let task = started as? BGContinuedProcessingTask else { return }
                // A task that arrives after its wait gave up has no export to run: ending it at once is what
                // the system asks of a task nobody uses.
                guard let waiting else { return task.setTaskCompleted(success: false) }
                waiting.resume(returning: ContinuedExportTask(task))
                Self.waiting = nil
            }
        }
    }

    /// Asks the system for a task from the user's tap, and waits for the one it starts. The request fails
    /// when the system cannot start the task at once, since a tap that cannot start its export now is better
    /// told so than queued behind other work.
    static func begin(title: String) async -> ContinuedExportTask? {
        let request = BGContinuedProcessingTaskRequest(
            identifier: identifier, title: title, subtitle: "Making your card")
        request.strategy = .fail
        waits += 1
        let wait = waits
        return await withCheckedContinuation { continuation in
            waiting = continuation
            do {
                try BGTaskScheduler.shared.submit(request)
            } catch {
                waiting = nil
                continuation.resume(returning: nil)
                return
            }
            // A task the system never starts must not hold the export back.
            Task {
                try? await Task.sleep(for: .seconds(5))
                guard waits == wait else { return }
                waiting?.resume(returning: nil)
                waiting = nil
            }
        }
    }

    func report(done: UInt64, total: UInt64) {
        task.progress.totalUnitCount = Int64(clamping: total)
        task.progress.completedUnitCount = Int64(clamping: done)
    }

    func onExpiry(_ handler: @escaping @Sendable () -> Void) {
        task.expirationHandler = handler
    }

    func end(success: Bool) {
        task.setTaskCompleted(success: success)
    }
}

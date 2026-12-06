// Gives an engine's GPU up when the app goes to the background, and keeps a running export out of suspension.

import CraftBridgeFFI
import Foundation
import UIKit
import os

/// Applies a ``BackgroundPolicy`` to one engine for the life of the app, and sees to every export that is
/// running when the app leaves the foreground.
///
/// **The GPU.** Under ``BackgroundPolicy/cpuWhenBackgrounded`` the controller calls ``Engine/suspendGpu()``
/// once the app has entered the background and ``Engine/resumeGpu()`` when it returns, and then attaches
/// the layer of a ``PreviewTarget`` again, since the engine's surface went with its device. Under
/// ``BackgroundPolicy/keepGpu`` it does neither.
///
/// **A running export**, whichever policy, whatever folders the engine was started in. An export holds the
/// pending-export journal's file lock, and iOS terminates an app that is suspended while it holds a lock
/// in a container shared with an extension, as an App Group's is; it also holds the GPU device it took at
/// its start until it ends, whatever ``Engine/suspendGpu()`` drops, and no GPU work may be submitted once
/// the app is suspended. The core cannot see suspension, so every export handed to ``protect(_:)`` runs
/// under a background task from the moment it starts to the moment it ends, which keeps the app out of
/// suspension for as long as the system allows. When the system is about to stop the app the export is
/// cancelled, which the engine honours at its next progress report, and the task ends when the export
/// has: an export that has not stopped by the time the system's grace runs out takes the app with it, as
/// any task that outlasts its time does. Nothing here is conditional on an App Group, since the GPU
/// device is the app's own whatever its folders are.
///
/// **A held export**, for an app that the system itself keeps running: an iOS 26 continued processing
/// task, or any other way the system holds the app. The app says so when it starts the job — a job begun
/// with ``protect(_:systemHeld:)`` is held from its first moment, and ``systemHeld(_:)`` says the same
/// for a job the controller already runs — and says so no longer with
/// ``systemHeldNoLonger(_:)`` the moment the system's hold is gone. While the word stands the engine's
/// task runs beside the system's and its time is not the export's: its expiry ends that task and cancels
/// nothing, and entering the background with no task to grant leaves the export running under the
/// system's task. From the word that the hold is gone the job is protected as one never said held: a task
/// of the engine's is asked for it at once, and the export is cancelled where the system grants none, or
/// when that task runs out. A job never said held is protected as before, on every version. The app keeps
/// its own system task fed with the export's progress: only that task sees what the system does with it.
///
/// ``Engine/suspendGpu()`` waits its turn behind a running export, so the GPU is given up once the
/// export has ended, and the export keeps the device it renders on until then.
@MainActor
public final class BackgroundController {
    /// What the controller does with the GPU.
    public let policy: BackgroundPolicy
    /// The failure of the last GPU hand-over the controller made on its own, which no caller can be
    /// told of: the engine was shut down, or the layer could not be attached again. Nil while the last
    /// one went through.
    public private(set) var lastFailure: (any Error)?

    private let engine: Engine
    private let preview: PreviewTarget
    private let host: any BackgroundHost
    private let lifecycle: Lifecycle
    private var running: [ObjectIdentifier: Running] = [:]
    private let transitions = Turns()

    /// A running export, and the system's grant that keeps the app running for it, when there is one.
    private struct Running {
        let job: ExportJob
        var task: Int?
        /// Whether a task of the system is said to hold the app for this job. The expiry handler reads it
        /// off the main thread, so it sits in a lock that ``systemHeldNoLonger(_:)`` flips too.
        let systemHeld: OSAllocatedUnfairLock<Bool>
    }

    /// Applies `policy` to `engine` from now on: it listens for the app entering the background and
    /// returning to the foreground. `preview` is the target whose layer is attached again after the GPU
    /// came back.
    package nonisolated init(
        engine: Engine,
        policy: BackgroundPolicy = .default,
        preview: PreviewTarget,
        host: any BackgroundHost = UIKitHost()
    ) {
        self.engine = engine
        self.policy = policy
        self.preview = preview
        self.host = host
        lifecycle = Lifecycle(center: host.notifications)
        lifecycle.listen(for: self)
    }

    /// Keeps the app out of suspension while `job` runs, and cancels it before the system stops the app.
    /// Every export started through `EffectsEngine.export` is handed here. A job the system grants no
    /// time for is cancelled when the app enters the background, since nothing would keep it out of
    /// suspension then. A job handed here again keeps the task it holds. `systemHeld` says that a task of
    /// the system holds the app for the job, from its first moment and until ``systemHeldNoLonger(_:)``
    /// takes the word back: a held job is protected as this type's own comment spells out.
    public func protect(_ job: ExportJob, systemHeld: Bool = false) {
        let key = ObjectIdentifier(job)
        // A second task for a job already held would replace the first here, which then never ends, and
        // the system stops an app whose task outlives its time.
        guard running[key] == nil else { return }
        let held = OSAllocatedUnfairLock(initialState: systemHeld)
        running[key] = Running(job: job, task: begin(for: job, held: held), systemHeld: held)
        Task {
            // The text and not `result`: only the job's end matters here, and reading the value would build a
            // tree of the whole reply for every job, a binding's too, which reads the text to be spared it.
            _ = try? await job.resultJSON
            finished(key)
        }
    }

    /// Says that a task of the system holds the app for `job` — the word a door's `systemHeld` says at
    /// the start, said here instead for a job the controller already runs: while it stands the engine's
    /// own task expires without touching the export, as ``protect(_:systemHeld:)`` spells out. A job the
    /// controller does not run is left as it is.
    public func systemHeld(_ job: ExportJob) {
        running[ObjectIdentifier(job)]?.systemHeld.withLock { $0 = true }
    }

    /// Takes back the word given to ``protect(_:systemHeld:)`` that a task of the system holds the app for
    /// `job`: from here the job is protected as one never said held, and the controller asks its own task
    /// of the system for it — the task it holds, if it has one whose time has not run out, or a new one
    /// now, with the job cancelled where the system grants none. A job the controller no longer runs is
    /// left as it is.
    public func systemHeldNoLonger(_ job: ExportJob) {
        let key = ObjectIdentifier(job)
        guard let export = running[key] else { return }
        export.systemHeld.withLock { $0 = false }
        guard export.task == nil else { return }
        if let task = begin(for: export.job, held: export.systemHeld) {
            running[key]?.task = task
        } else {
            export.job.cancel()
        }
    }

    /// Waits until every hand-over the controller started has answered, so a caller or a test reads the
    /// engine's state once the controller is done with it.
    public func settled() async {
        await transitions.settled()
    }

    /// What the app entering the background asks of the controller: first the exports, at once, then the
    /// GPU, in turn after the hand-over before it.
    package func enteredBackground() async {
        holdExports()
        guard policy == .cpuWhenBackgrounded else { return }
        await next { try await $0.engine.suspendGpu() }
    }

    /// What the app returning to the foreground asks of the controller: a device again, and the layer
    /// back on it.
    package func returnedToForeground() async {
        guard policy == .cpuWhenBackgrounded else { return }
        await next {
            // Nil says the engine holds a device; the note says why it renders on the CPU, which is no
            // failure and leaves nothing to attach a layer to.
            if try await $0.engine.resumeGpu() == nil {
                try await $0.preview.reattach()
            }
        }
    }

    private func begin(for job: ExportJob, held: OSAllocatedUnfairLock<Bool>) -> Int? {
        // The task's own token, which its expiry handler ends for a held job: the handler is made before
        // the system names the task, and one task's expiry may end only that task, once.
        let token = OSAllocatedUnfairLock<Int?>(initialState: nil)
        let task = host.beginTask(named: "CraftBridge export") { [weak self] in
            if held.withLock({ $0 }) {
                // A task of the system holds the app for this job: this task's time running out says
                // nothing of the export, which runs on under the system's task. The system stops an app
                // whose task outlives its time all the same, so this one ends here and now.
                if let controller = self, let task = token.withLock({ $0 }) {
                    Task { @MainActor in controller.expired(task) }
                }
            } else {
                job.cancel()
            }
        }
        token.withLock { $0 = task }
        return task
    }

    /// What the expiry of a held export's own task leaves: that task, and no other, ends — once, since
    /// only its own expiry calls this — and the export's record forgets it, so the export's end does not
    /// end it a second time.
    private func expired(_ task: Int) {
        for (key, export) in running where export.task == task {
            running[key]?.task = nil
        }
        host.endTask(task)
    }

    private func finished(_ key: ObjectIdentifier) {
        if let task = running.removeValue(forKey: key)?.task {
            host.endTask(task)
        }
    }

    /// Asks again for the time of every export the system granted none, and cancels the ones it still
    /// grants none: they would run on, unprotected, into suspension. An export the app says a task of the
    /// system holds is passed over: the system is not about to stop the app it holds, so the export keeps
    /// running under that task and needs no time of the engine's here.
    private func holdExports() {
        for (key, export) in running where export.task == nil && !export.systemHeld.withLock({ $0 }) {
            if let task = begin(for: export.job, held: export.systemHeld) {
                running[key]?.task = task
            } else {
                export.job.cancel()
            }
        }
    }

    /// Runs `step` once the hand-overs before it have answered, so a suspend and a resume reach the
    /// engine in the order the app made them, and keeps its failure.
    private func next(_ step: @escaping @MainActor (BackgroundController) async throws -> Void) async {
        await transitions.run { [weak self] in
            guard let self else { return }
            do {
                try await step(self)
                lastFailure = nil
            } catch {
                lastFailure = error
            }
        }
    }
}

/// The app's lifecycle notifications, handed to a controller that is set once it exists, since a
/// notification can arrive before the controller's initializer has returned and the controller is an actor's.
/// The observers are removed when this is let go, so a controller that goes ends its listening with it.
private final class Lifecycle: @unchecked Sendable {
    private struct Target: @unchecked Sendable {
        weak var controller: BackgroundController?
    }

    private let center: NotificationCenter
    private let target = OSAllocatedUnfairLock(initialState: Target())
    private var tokens: [any NSObjectProtocol] = []

    init(center: NotificationCenter) {
        self.center = center
        tokens = [
            observe(UIApplication.didEnterBackgroundNotification) { await $0.enteredBackground() },
            observe(UIApplication.willEnterForegroundNotification) { await $0.returnedToForeground() },
        ]
    }

    deinit {
        for token in tokens {
            center.removeObserver(token)
        }
    }

    /// Hands the notifications to `controller` from now on.
    func listen(for controller: BackgroundController) {
        target.withLock { $0.controller = controller }
    }

    private func observe(
        _ name: Notification.Name,
        _ event: @escaping @MainActor (BackgroundController) async -> Void
    ) -> any NSObjectProtocol {
        center.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
            guard let controller = self?.target.withLock({ $0.controller }) else { return }
            Task { @MainActor in await event(controller) }
        }
    }
}

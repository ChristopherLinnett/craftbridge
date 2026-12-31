// Gives an engine's GPU up when the app goes to the background, and keeps a running export out of suspension.

import CraftBridgeFFI
import Foundation
import UIKit
import os

/// Applies a ``BackgroundPolicy`` to one engine for the life of the app, and sees to every export that is
/// running when the app leaves the foreground.
///
/// **The GPU.** Under ``BackgroundPolicy/cpuWhenBackgrounded`` the controller has the engine's
/// ``PreviewTarget``, the owner of its default preview slot, give the GPU up (``Engine/suspendGpu()``) once the app
/// has entered the background, and ask for it again (``Engine/resumeGpu()``) when it returns and attach the
/// layer it remembers, since the engine's surface went with its device: each a step of the target's turn. Each
/// takes its place, in the controller's own order and in the target's turn, as one step, in the notification's own
/// callback, before any task of the controller's starts, so a preview made once the notification is out waits for
/// it. The suspension waits for nothing, neither a preview nor the resume before it, as ``PreviewTarget`` says, and a
/// resume whose turn comes once the app has left again asks for nothing. Under
/// ``BackgroundPolicy/keepGpu`` it does neither. A GPU still starting when the app leaves is given up the same way,
/// with no wait for more than the program being compiled, a second at the most, and submits nothing afterwards.
///
/// The engine takes the suspension at its next call, which an export under way holds up until it has ended, and an
/// iPhone refuses the GPU's work a fraction of a second after the app has entered the background. So in that same
/// callback, before it returns to the system, the engine is told to use its GPU no more (``Engine/retireGpu()``): the
/// picture an export waits for, and each one after it, is drawn on the CPU, whose pictures are the GPU's to within
/// EffectCraft's own tolerance.
///
/// **A running export**, whichever policy, whatever folders the engine was started in. An export holds the
/// pending-export journal's file lock, and iOS terminates an app that is suspended while it holds a lock
/// in a container shared with an extension, as an App Group's is; it also holds the GPU device it took at
/// its start until it ends, though it draws on it no more unless the policy keeps the GPU, and no GPU work may be
/// submitted once the app is suspended. The core cannot see suspension, so every export handed to ``protect(_:)`` runs
/// under a background task from the moment it starts to the moment it ends, which keeps the app out of
/// suspension for as long as the system allows. When the system is about to stop the app the export is
/// cancelled, which the engine honours at its next progress report, and the task ends when the export
/// has: an export that has not stopped by the time the system's grace runs out takes the app with it, as
/// any task that outlasts its time does. Nothing here is conditional on an App Group, since the GPU
/// device is the app's own whatever its folders are.
///
/// **A held export**, for an app that the system itself keeps running: an iOS 26 continued processing
/// task, or any other way the system holds the app. The app says so with ``systemHeld(_:)``, on the main
/// actor on the line after the call that started the job answers, and says so no longer with
/// ``systemHeldNoLonger(_:)`` the moment the system's hold is gone. While the word stands the engine's
/// task runs beside the system's and its time is not the export's: its expiry ends that task and cancels
/// nothing, and entering the background with no task to grant leaves the export running under the
/// system's task. From the word that the hold is gone the engine's task is the export's again: the job
/// keeps the task it holds, or one is asked for it at once, since the app may have left the foreground
/// already, and the export is cancelled where the system grants none, or when that task runs out. A job
/// never said held is protected as before, on every version. The app keeps its own system task fed with
/// the export's progress: only that task sees what the system does with it.
///
/// The word takes effect from where it is said. The controller acts on a job of its own accord only on
/// the main actor, when the job's task runs out or as the app enters the background — and either can
/// come between the door handing the job to ``protect(_:)`` and the line an app says
/// ``systemHeld(_:)`` on: where the system granted the engine no task of its own, an entry into the
/// background in between sees to a job the word has not yet covered, and the word cannot undo it. A door
/// that starts a job already held closes that gap: ``protectHeld(_:)`` records the job and the word in
/// the one main-actor step, and every door that starts a job has a held variant built on it, so each
/// can start a job held from its first moment. Every decision about a job's task is made on the main
/// actor, where UIKit calls a task's expiry, so each task is ended once, by whichever comes first of
/// the two that end it: a held export's expiry, or the job's end.
///
/// An export the app leaves behind goes on as slowly as the CPU draws, and stays on the CPU once the app is back: the
/// GPU the return asks for is the next render's. An export that still waits for a GPU that is starting renders on the
/// CPU from its first picture.
@MainActor
public final class BackgroundController {
    /// What the controller does with the GPU.
    public let policy: BackgroundPolicy
    /// The failure of the last GPU hand-over the controller made on its own, which no caller can be
    /// told of: the engine was shut down, or the layer could not be attached again. Nil while the last
    /// one went through. One that another has followed by the time it ends says nothing here.
    public private(set) var lastFailure: (any Error)?

    private let preview: PreviewTarget
    /// The number of the last hand-over and whether the app was leaving in it, held while a hand-over takes its two
    /// places, so the last word and the last place in the target's turn are one hand-over's, whatever threads their
    /// callbacks run on: a return that took its place ahead of the leave before it would leave an app in the foreground
    /// without its GPU.
    private nonisolated let last = OSAllocatedUnfairLock(initialState: (number: 0, leaving: false))
    /// What runs at each stage of a hand-over taking its two places, under ``last``: nothing, unless a test
    /// places two callbacks there to see whether one can take its places inside the other's pair.
    package nonisolated let reservationCheckpoint = OSAllocatedUnfairLock<@Sendable (ReservationStage) -> Void>(
        initialState: { _ in })

    /// How far a hand-over has gone in taking its two places, as ``reservationCheckpoint`` hears it.
    package enum ReservationStage: Sendable {
        /// Its place in the controller's own line is taken, and its place in the preview target's turn not yet.
        case betweenLines
        /// Both its places are taken.
        case afterBoth
    }
    private let host: any BackgroundHost
    private let lifecycle: Lifecycle
    private var running: [ObjectIdentifier: Running] = [:]
    /// The hand-overs under way, which ``settled()`` waits for. What each of them waits for is the target's turn alone.
    private let transitions = Turns()

    /// A running export, the system's grant that keeps the app running for it when there is one, and
    /// whether the app says a task of the system holds the app for it.
    private struct Running {
        let job: ExportJob
        var task: Int?
        var systemHeld = false
    }

    /// Applies `policy` from now on to the engine `preview` previews: it listens for the app entering the
    /// background and returning to the foreground. `preview`, the owner of the engine's default preview slot, is what
    /// gives the GPU up and asks for it again, and attaches its layer again after the GPU came back.
    package nonisolated init(
        policy: BackgroundPolicy = .default,
        preview: PreviewTarget,
        host: any BackgroundHost = UIKitHost()
    ) {
        self.policy = policy
        self.preview = preview
        self.host = host
        lifecycle = Lifecycle(center: host.notifications)
        lifecycle.listen(for: self)
    }

    /// Keeps the app out of suspension while `job` runs, and cancels it before the system stops the app.
    /// Every export started through `EffectsEngine` is handed here, or to ``protectHeld(_:)``. A job the
    /// system grants no time for is cancelled when the app enters the background, since nothing would keep
    /// it out of suspension then. A job handed here again keeps the task it holds.
    public func protect(_ job: ExportJob) {
        start(job, systemHeld: false)
    }

    /// Like ``protect(_:)``, and says at once that a task of the system holds the app for `job`: the word
    /// is recorded in the same main-actor step that records the job, so the job is held from its first
    /// moment — no task's expiry and no entry into the background can find it before the word covers it,
    /// which is what ``systemHeld(_:)`` said later cannot promise. The held doors of `EffectsEngine`
    /// hand jobs here; an app hands a job of its own here when it starts it already held. A job handed
    /// here again keeps the task it holds and its word.
    public func protectHeld(_ job: ExportJob) {
        start(job, systemHeld: true)
    }

    /// The one step that takes a job in: its record, the engine's own task asked beside whatever else
    /// holds the app, the word if the start itself is held, and the wait for the job's end — all on the
    /// main actor, as one step, so no other step can come between the record and the word.
    private func start(_ job: ExportJob, systemHeld held: Bool) {
        let key = ObjectIdentifier(job)
        // A second task for a job already held would replace the first here, which then never ends, and
        // the system stops an app whose task outlives its time.
        guard running[key] == nil else { return }
        running[key] = Running(job: job, task: begin(for: key), systemHeld: held)
        Task {
            // The text and not `result`: only the job's end matters here, and reading the value would build a
            // tree of the whole reply for every job, a binding's too, which reads the text to be spared it.
            _ = try? await job.resultJSON
            finished(key)
        }
    }

    /// Says that a task of the system holds the app for `job`, until ``systemHeldNoLonger(_:)``: from this
    /// line the expiry of the job's own task ends that task and leaves the export running, as this type's
    /// paragraph on a held export spells out — including why a word said on the line after a door answers
    /// holds the job only from that line, and which doors start a job held before anything can see it
    /// unprotected. A job the controller does not run is left as it is.
    public func systemHeld(_ job: ExportJob) {
        running[ObjectIdentifier(job)]?.systemHeld = true
    }

    /// Takes back the word ``systemHeld(_:)`` gave for `job`: from here the engine's task is the job's
    /// again. It keeps the task of the engine's it holds, or one is asked for it now, and the job is
    /// cancelled where the system grants none. A job the controller no longer runs is left as it is.
    public func systemHeldNoLonger(_ job: ExportJob) {
        let key = ObjectIdentifier(job)
        guard let export = running[key] else { return }
        running[key]?.systemHeld = false
        if export.task == nil {
            askTime(for: key)
        }
    }

    /// Waits until every hand-over the controller started has answered, so a caller or a test reads the
    /// engine's state once the controller is done with it.
    public func settled() async {
        await transitions.settled()
    }

    /// What the app entering the background asks of the controller: first the exports, then the GPU, both at once.
    package func enteredBackground() async {
        await enteredBackground(in: handOverPlace(leaving: true))
    }

    /// What the app returning to the foreground asks of the controller: a device again, and the layer
    /// back on it.
    package func returnedToForeground() async {
        await returnedToForeground(in: handOverPlace(leaving: false))
    }

    /// The places of a GPU hand-over, taken at once, from any thread: in the controller's own line of hand-overs
    /// and in the preview target's turn, as one step under ``last``. None where the policy hands nothing over. An app
    /// heard to leave has its engine told in the same step to use its GPU no more, so the word is out before the
    /// system's callback returns, and before any return that comes after it.
    fileprivate nonisolated func handOverPlace(leaving: Bool) -> HandOverPlace? {
        guard policy == .cpuWhenBackgrounded else { return nil }
        return last.withLock { last in
            last = (last.number + 1, leaving)
            if leaving { preview.retireGpu() }
            let checkpoint = reservationCheckpoint.withLock { $0 }
            let controller = transitions.reserve()
            checkpoint(.betweenLines)
            let target = preview.reservePlace()
            checkpoint(.afterBoth)
            return HandOverPlace(number: last.number, controller: controller, target: target)
        }
    }

    /// ``enteredBackground()`` in the places `place` holds, taken when the app was heard to leave.
    fileprivate func enteredBackground(in place: HandOverPlace?) async {
        holdExports()
        guard let place else { return }
        await handOver(in: place) { try await self.preview.suspendGpu(in: place.target) }
    }

    /// ``returnedToForeground()`` in the places `place` holds, taken when the app was heard to return.
    fileprivate func returnedToForeground(in place: HandOverPlace?) async {
        guard let place else { return }
        await handOver(in: place) {
            _ = try await self.preview.resumeGpu(in: place.target, unless: { self.last.withLock { $0.leaving } })
        }
    }

    private func begin(for key: ObjectIdentifier) -> Int? {
        host.beginTask(named: "CraftBridge export") { [weak self] in self?.expired(key) }
    }

    /// The system's word, on the main actor, that the time of the task of the export `key` names runs out.
    /// That task is the one the export's record holds: an export holds one task of the engine's at a time,
    /// a new one is asked only while it holds none, and UIKit calls a task's handler once and none for a
    /// task that has ended. A held export's task ends here and now, since the system stops an app whose
    /// task outlives its time, and the export runs on under the system's task; any other export is
    /// cancelled, and its task ends with it.
    private func expired(_ key: ObjectIdentifier) {
        guard let export = running[key] else { return }
        if !export.systemHeld {
            export.job.cancel()
        } else if let task = export.task {
            running[key]?.task = nil
            host.endTask(task)
        }
    }

    private func finished(_ key: ObjectIdentifier) {
        if let task = running.removeValue(forKey: key)?.task {
            host.endTask(task)
        }
    }

    /// Asks the system for time for the export `key` names, which holds no task of the engine's, and
    /// cancels the export where it grants none: it would run on, unprotected, into suspension.
    private func askTime(for key: ObjectIdentifier) {
        if let task = begin(for: key) {
            running[key]?.task = task
        } else {
            running[key]?.job.cancel()
        }
    }

    /// Asks again for the time of every export the system granted none. An export the app says a task of
    /// the system holds is passed over: the system is not about to stop the app it holds, so the export
    /// keeps running under that task and needs no time of the engine's here.
    private func holdExports() {
        for (key, export) in running where export.task == nil && !export.systemHeld {
            askTime(for: key)
        }
    }

    /// Runs `step`, a hand-over's, which waits for its turn itself, in `place`, and keeps how it went, unless another
    /// hand-over has followed by then, whose word stands however late this one ends.
    private func handOver(in place: HandOverPlace, _ step: @MainActor () async throws -> Void) async {
        await place.controller.runAhead {
            let failure: (any Error)?
            do {
                try await step()
                failure = nil
            } catch {
                failure = error
            }
            if last.withLock({ $0.number }) == place.number { lastFailure = failure }
        }
    }
}

/// Where a GPU hand-over runs: its place in the controller's line of hand-overs, and in the preview target's turn. Its
/// number tells whether it is the last one.
private struct HandOverPlace: Sendable {
    let number: Int
    let controller: Ticket
    let target: Ticket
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
            observe(UIApplication.didEnterBackgroundNotification, leaving: true) { await $0.enteredBackground(in: $1) },
            observe(UIApplication.willEnterForegroundNotification, leaving: false) {
                await $0.returnedToForeground(in: $1)
            },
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

    /// Hands the notification `name` to the controller: the places of its hand-over taken at once, in the callback,
    /// since a preview the app makes as it hears the same notification takes its place before a task started here
    /// runs; then `event`, from a task on the main actor, in those places.
    private func observe(
        _ name: Notification.Name, leaving: Bool,
        _ event: @escaping @MainActor (BackgroundController, HandOverPlace?) async -> Void
    ) -> any NSObjectProtocol {
        center.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
            guard let controller = self?.target.withLock({ $0.controller }) else { return }
            let place = controller.handOverPlace(leaving: leaving)
            Task { @MainActor in await event(controller, place) }
        }
    }
}

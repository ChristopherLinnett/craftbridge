# Background exports

An export of seconds ends before the platform cares where the app is. An export of minutes must survive the app leaving the foreground — and, on Android, the phone going to sleep mid-export. Both platforms have a recipe, the Postcard Studio samples implement both, and every Swift and Kotlin block here is a run of lines of the samples' own code, so the gate compiles what you read.

Where the export is short and the app stays open, the plain calls of the integration guides ([iOS](integration-ios.md), [Android](integration-android.md)) are enough.

## iOS: continued processing, and the journal

**iOS 26 and later.** The app starts the export from the user's tap inside a `BGContinuedProcessingTask`, reports CraftBridge's progress to it, and the system shows that progress and lets the export run when the app goes away. The launch handler must be registered before the app finishes launching — the sample does it like this:

```swift
static func registerBackgroundTask() {
    if #available(iOS 26.0, *) {
        ContinuedExportTask.register()
    }
}
```

The engine's own background task is taken for the export beside that task, on every version, and its time runs out whatever else holds the app — so the app says which task holds the app for the export. There are two moments a hold can come from. `engine.background.systemHeld(job)`, said on the main actor, holds the job from the line it is said on: where the system granted the engine no task of its own, an app entering the background between the door's answer and that line sees to the job before the word lands. The held doors — `engine.exportHeld`, `engine.templates.renderHeld`, `engine.jobHeld` and `engine.jobJSONHeld` — start a job already held: their word reaches the controller in the very step that takes the job in, so nothing can find it unprotected (`BackgroundController` says when each takes effect). The sample says the word on the line after the export answers, and only while its task still holds:

```swift
} else if task != nil {
    // The system's task holds the app for this export, and the engine's own task is a bystander.
    engine.background.systemHeld(job)
}
```

While the word stands the engine's own task is a bystander, and `engine.background.systemHeldNoLonger(job)` says the hold is gone, which makes the engine's own task the export's again; `BackgroundController`'s paragraph on a held export says what each does, in the order they come.

For renders to keep the GPU in the background, the app carries the `com.apple.developer.background-tasks.continued-processing.gpu` entitlement, asks for the GPU in its task request (`requiredResources = .gpu`, on a phone whose `BGTaskScheduler.supportedResources` holds it), and starts its engine with `background: .keepGpu` (`EffectsEngine.start(folders:gpu:background:)`). Without both — and Postcard Studio, which carries no such entitlement, keeps the default — the engine gives its GPU up once the app enters the background: every render started after that answers on the CPU, while the export already running keeps the device it took until it ends. What keeps the system's task is the progress moving: a task whose reported numbers do not move is taken back after about half a minute — seen at 32 s with no report made at all, and at 31 s from the first report when the same numbers (1 of 3000) came at every one of the engine's, ten times a second, while one frame was made. So the app reports the engine's progress to the task as it comes. While one frame takes longer than that wait, the engine's numbers, which count whole frames, do not move, and the same numbers reported again kept the task no longer than no report did: such an export loses the task, whatever the app reports. So does one that waits longer than that for the memory of [another engine's export](#two-engines-one-folder): it reports 0 of 0 all the while, and the handler below then cancels it, before it has written anything. An app that has two engines export at once can hold both exports in one task and report the frames of the two together, which move while either renders, or start the later export once the first has answered.

When the system takes its task back — the progress stalled, or the user stopped the export from the task's Live Activity, which reaches the app through the same handler — the work is to stop there (`BGTask.expirationHandler`: cancel any ongoing work). The handler goes on the task before the export is started, not after: the system may take the task back at any moment, the export's own start included, and a handler installed after a taking-back is never called for it. The handler acts on the run of the export it went on for, and on no other: each run keeps its own attempt — its stop word, and its job once the engine has taken it — and a callback that lands after its own run has answered does nothing, stopping nothing of a retry that has begun since. Until there is a job to stop, the taking-back is remembered, and the export's own first step — the lines just after the door answers — does what the handler would have: cancel, and say the hold is gone, so that the engine's own task, where the system grants one, keeps the app running while the cancelled export winds down and deletes what it wrote:

```swift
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
```

The handler must cancel; it cannot ask why the system took the task back. The user's stop in the task's Live Activity reaches the app through this same handler — Apple says that when a person cancels a task through the interface, the framework invokes the task's expiration handler, and the app handles the failure — and the handler is called without a word of which it is answering. Saying only `systemHeldNoLonger(job)` there would stop nothing the user stopped: the engine's own task, or the replacement asked for at once, would hold the app for the export again, and `BackgroundController` ends a held job only when a replacement is refused or the remaining task runs out, never because a person pressed stop.

The task ends with the export, well or not:

```swift
do {
    _ = try await job.result
    task?.end(success: true)
} catch {
    task?.end(success: false)
    throw error
}
```

**iOS 17 to 25.** There is no continued processing task; the export continues for the short time iOS grants a backgrounded app, which `EffectsEngine` covers with a background task of its own for every export, on every version. Nothing is reported to the system; when the system is about to stop the app before the export ends, the engine cancels the export. A simulator has no continued processing task — `BGTaskScheduler.submit` refuses the sample's request for one as unavailable — so a run on a simulator is an iOS 17-to-25 run whatever the simulator's version: what the continued processing recipe does is proved on devices only, and no simulator log stands for a phone.

**The journal (every version, both platforms).** While an export runs, the engine keeps a journal of every file it is about to write. An export that is cancelled or fails deletes those files itself before it answers, so a file at an output path always means a finished render; the one exception is a queue that fails at one item or is cancelled, which keeps the files of the items it finished, as `renderQueue.list` reports them; a panic keeps none. A file the disk will not let go of stays in the journal, and the next `start` deletes it. When the *system* ends the process mid-export — its time ran out, or it was killed — the next `start` removes the half-written movie at the output and reports what it removed. It removes a movie the export had just finished as well, when the process ended before the call could answer, since nobody was told of that movie. A file that something else has put in that movie's place stays, after a kill and after a cancel alike, unless it was put there in one of two short moments, in which it goes as the movie would: between the exporter's last write and the engine's first look at the movie, and between the engine's look before a removal and the removal itself. What the start removed:

```swift
let stopped = try engine.recovery().removed
```

The sample reads this at start and offers to export again: the movie the killed export was writing is gone, so the app's job after `start` is to offer a retry, not to look for the file.

The journal lists only what the export is about to write, and the start touches nothing else. EffectCraft's exporter keeps two things of its own beside an output, under names it draws as it makes them, and removes each as the export ends, which a kill prevents; no listing can name them, and nothing at the start tells them from what another export or the app made under such a name, so the start leaves them as the kill left them and `recovery()` names neither:

- an empty folder, `.effectcraft-cleanup-` and six letters, in the folder of an output the export was making where no file stood. One the kill caught as it was being removed is called `.effectcraft-retire-` and sixteen letters. Where the export made that folder itself, as a segmented sequence makes each segment's, the start leaves it too, since it holds the exporter's folder, and names it among `untouched`;
- where a file already stood at the output, the exporter's recovery file, `effectcraft-recovery-` and six letters, in the folder above the output's folder, or in the output's own folder where the exporter cannot write above it on the same volume. It holds what the export had rendered and, once the exporter had begun writing over the earlier file, that file's bytes.

The earlier file stays as it was, among the paths `untouched` names, when the kill came before the exporter began writing over it; once it had begun, the start deletes the file with the rest. An app that renders each export to a path where nothing stands, as both samples do, meets only the empty folder, in the folder it renders into. An export with `allowMissing` leaves neither: the exporter then writes at the output from the start, so once it has begun there the start deletes an earlier file with the rest.

## Android: a foreground service, and a wake lock beside it

Android ends a backgrounded app's work quickly; a foreground service is the sanctioned way to run minutes of work. Two things are needed and each does one job: the **foreground service** keeps the process alive, and a **partial wake lock** keeps the CPU awake for the export's length.

### The service

Declare it with both renderable types and the permissions each needs — the type chosen at start decides which permission answers for it:

```xml
<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />
<uses-permission android:name="android.permission.FOREGROUND_SERVICE_DATA_SYNC" />
<uses-permission android:name="android.permission.FOREGROUND_SERVICE_MEDIA_PROCESSING" />
<uses-permission android:name="android.permission.WAKE_LOCK" />
<uses-permission android:name="android.permission.POST_NOTIFICATIONS" />
```

```xml
<service
    android:name=".ExportService"
    android:exported="false"
    android:foregroundServiceType="mediaProcessing|dataSync" />
```

Start the service from the user's tap, while the app is still in the foreground, and always give it a type:

```kotlin
startForeground(NOTIFICATION_ID, notification.showing(0uL, 0uL), foregroundServiceType())
```

```kotlin
private fun foregroundServiceType(): Int =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
        ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING
    } else {
        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
    }
```

`mediaProcessing` is the type built for media work and exists from Android 15 (`SDK_INT >= 35`); on Android 10–14 it does not — Android 14 rejects it, and a type-less start, so `dataSync` stands in until 15. Both types need their declaration in the Play Console.

Android can still refuse the start, and `startForeground` then throws: `ForegroundServiceStartNotAllowedException` for a start from the background (Android 12 and later) or for a type whose time is spent (Android 15), `InvalidForegroundServiceTypeException` or `MissingForegroundServiceTypeException` for a type it does not take, and `SecurityException` for a type whose permission the app lacks (Android 14 and later). Thrown out of `onStartCommand`, it ends the app. The first three are kinds of `IllegalStateException`, so the sample catches the two classes, shows the refusal as the export's failure, in Android's words, and stops the service:

```kotlin
private fun startedInForeground(): Boolean {
    val refused =
        try {
            host.startInForeground()
            return true
        } catch (refusal: IllegalStateException) {
            refusal
        } catch (refusal: SecurityException) {
            refusal
        }
    host.exportIs(ExportState.Failed(refused.message.orEmpty()))
    host.stop()
    return false
}
```

`startForeground` also throws `IllegalArgumentException`, for a type the manifest does not declare. That is the app's own mistake, and catching it saves nothing: Android has not taken the start when it throws, and ends the app as the service stops (`Context.startForegroundService() did not then call Service.startForeground()`), so the sample leaves it to fail where it is made.

That code is `ForegroundExport`'s, which holds what the service does when it is started, stopped and timed out, and reaches Android only through the service's `ExportHost`, so its unit tests hold each rule of this recipe.

From Android 15 the clock runs: when the type's time limit is spent Android calls `onTimeout`, and the service must stop within a few seconds or Android ends the app. Cancelling the job stops the export, but the engine sees the stop only at its next progress report and then winds the export down, which can outlast Android's wait, so the sample cancels the job and stops the service once the export has ended or `STOP_GRACE` has passed, whichever comes first:

```kotlin
override fun onTimeout(
    startId: Int,
    fgsType: Int,
) {
    export.timedOut()
}
```

```kotlin
fun timedOut() {
    val export = exporting ?: return
    export.cancel()
    scope.launch {
        delay(STOP_GRACE)
        // An export that has ended has stopped the service itself.
        if (!export.isCompleted) host.stop()
    }
}
```

Android can deliver the timeout before the export's own block has run, and can destroy the timed-out service and hand the start to a fresh instance while that export still winds down. So the job starts in a way that its body always runs, and whatever reaches it first still ends the export and stops the service within the grace; and a fresh export waits for the stopped one's wind-down before it begins — one export at a time touches the card, its engine and its movie.

A process that goes before its export has wound down leaves the partial movie to the engine's journal ([If the system kills anyway](#if-the-system-kills-anyway)).

The service shows the export's progress in its notification (the sample re-notifies each report) and ends itself — `stopForeground` and `stopSelf` — however the export ends.

### The wake lock

A foreground service keeps the process alive; it does not keep the CPU awake. A phone off its charger with the screen off suspends the CPU in the middle of an export that holds nothing: the V5a measurements for issue #383 saw a phone asleep for up to 855 ms in one export, and its exports take up to 80 % longer than the same export kept awake; the baseline's own series of that phone ranges 1742–2206 ms with the phone left to sleep against 1741–1756 ms kept awake (`conformance/effects/baseline.toml`). So beside the service the app holds a **partial** wake lock — CPU awake, screen free to sleep — for exactly the export's length, released however the export ends. The sample keeps that rule in two small pieces (`ExportWakeLock.kt`): an interface and a combinator that takes and lets go around the export,

```kotlin
suspend fun <T> ExportLock.heldDuring(export: suspend () -> T): T {
    acquire()
    try {
        return export()
    } finally {
        release()
    }
}
```

and a `PartialWakeLock` taken with a backstop timeout, so even a wedged process frees the CPU. Android lets a lock taken with a timeout go once that time has passed, whatever the app is doing, and the service may run for hours, so no timeout is far above every export's length. A lock that is not reference counted starts its timeout anew each time it is taken again, so the export takes it again at each progress report, which the engine makes every tenth of a second while an export runs (`PROGRESS_INTERVAL` in `craftbridge-core`): that is what lets the backstop be short, far above the time between two reports, and a minute is. Every path through `heldDuring` lets go — returned, failed, or cancelled:

```kotlin
lock.heldDuring {
    host.exportCard { done, total, _ ->
        lock.acquire()
        host.exportIs(ExportState.Running(done, total))
    }
}
```

Because the lock ends with the coroutine, a stop needs nothing special: the cancellation that ends the export ends the lock with it. When the timeout stops the service before the export has ended, the lock stays held until the export has wound down, or until its backstop passes.

### If the system kills anyway

A service is still killable — low memory ends even foreground services on small phones, and its timeout makes the service a foreground service no more. The engine's journal is the same on Android: the next start of the engine removes the partial movie at the output and reports it through `engine.core.recovery()`, and leaves what the journal cannot list, as [the journal's paragraphs](#ios-continued-processing-and-the-journal) say. Postcard Studio for Android does not read that report; it deletes the movie it is about to write before every export (`movie.delete()`, in the service's `exportCard`), and the user taps Export again.

## Two engines, one folder

One engine runs its exports one after another, so an app with one engine never meets this. An app with two documents open has two engines, and their exports can run at the same time where the phone has memory for both; where it has not, the later one waits for the other to end. EffectCraft's exporter keeps a folder to one export: from its first file there until it has answered, another engine's export through that exporter into the same folder fails with `CommandFailed` (`CommandFailedException` on Android), whose words end `another export is writing to <folder>; run these exports one at a time`. The refused export writes nothing, and the one that was there goes on. Exports with `allowMissing` share a folder with one another, and with no other export. A movie the device's hardware encoder makes neither keeps its folder nor is refused one, but asking for that encoder is no way round this: where the device declines the movie, EffectCraft's exporter makes it. Two engines that share a config folder share the export journal too, so an export to the very file the other is writing is refused whichever makes them, with `Io` (`IoException` on Android), which names the file. Engines with config folders of their own know nothing of each other's files: only the folder's lock stands between them, and a hardware-encoded movie takes none, so never have two of them write one file at a time. So give the exports that may run together a folder each, or start one once the other has answered.

The exporter keeps the folder by a `flock` on the folder itself, on both platforms: an exclusive one, or a shared one for an export with `allowMissing`. So a `flock` the app's own code holds on the folder it exports into counts as another export's. An exclusive one has every export through that exporter refused in the same words, with no other running. A shared one has only an export without `allowMissing` refused: one with it runs, and writes over the files there while the app still holds its lock, so a shared lock keeps no file of the folder as it was. Lock a file, or another folder, instead.

## Cross-checks

On iOS the continued processing task is asked for at the user's tap, and on Android the service is started from the tap too: a request made once the app has left the foreground is refused by iOS, and by Android from Android 12. The engine's own contract is the same on both: `progress` is the only clock to trust, cancelling the job (or the coroutine or task that awaits it) is the only stop, and the movie at the output is whole once the export has answered — a stopped export's files are deleted as it stops, and a killed one's at the next start.

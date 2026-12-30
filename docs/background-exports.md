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

For renders to keep the GPU in the background, the app carries the `com.apple.developer.background-tasks.continued-processing.gpu` entitlement, asks for the GPU in its task request (`requiredResources = .gpu`, on a phone whose `BGTaskScheduler.supportedResources` holds it), and starts its engine with `background: .keepGpu` (`EffectsEngine.start(folders:gpu:background:)`). Without both — and Postcard Studio, which carries no such entitlement, keeps the default — the engine uses its GPU no more from the moment the app enters the background, where the system refuses the GPU's work a fraction of a second later: an export under way draws the picture it is waiting for, and each one after it, on the CPU, as does one still waiting for a GPU that is starting and every render started while the app is away. Those pictures are the GPU's to within EffectCraft's own tolerance, and take as long as the CPU needs for them, of which the system leaves an app in the background far less: on an iPhone 12 Pro two seconds of 4K as PNGs, 20 s in front, took 28 s with the app away for eight of them. The export stays on the CPU until it ends, also once the app is back, and the next one renders on the GPU again. What keeps the system's task is the progress moving: a task whose reported numbers do not move is taken back after about half a minute — seen at 32 s with no report made at all, and at 31 s from the first report when the same numbers (1 of 3000) came at every one of the engine's, ten times a second, while one frame was made. So the app reports the engine's progress to the task as it comes. While one frame takes longer than that wait, the engine's numbers, which count whole frames, do not move, and the same numbers reported again kept the task no longer than no report did: such an export loses the task, whatever the app reports. So does one that waits longer than that for the memory of [another engine's export](#two-engines-one-folder): it reports 0 of 0 all the while, and the handler below then cancels it, before it has written anything. An app that has two engines export at once can hold both exports in one task and report the frames of the two together, which move while either renders, or start the later export once the first has answered.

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

**The journal (every version, both platforms).** An export renders its files in a hidden folder of its own, `.craftbridge-export-` and sixteen letters, in the output's folder, or in the nearest one above it that is there where the export has to make the output's. Where the app may put nothing new in an output's folder, the export has one in the app's models folder (`Folders.models`) as well, for a sequence whose every frame is kept; it holds empty files, and none of them moves. Once a movie is whole, or every frame of a sequence is, the files move to their outputs, so a file at an output path always means a finished render, and one that was already there is as it was until the new one, whole, takes its place. While the export runs, the engine keeps a journal of every file it is about to write and of its folders. An export that is cancelled or fails deletes both itself before it answers, but for two kinds of file: one that has taken an earlier file's place stays, since nothing keeps the one it replaced, and a queue that fails at one item or is cancelled keeps the files of the items it finished, as `renderQueue.list` reports them, though a panic keeps none of those. A file the disk will not let go of stays in the journal, and the next `start` deletes it. When the *system* ends the process mid-export — its time ran out, or it was killed — the next `start` removes the export's folders and the new files it had moved, and reports what it removed. It removes a movie the export had just finished as well, when the process ended before the call could answer, since nobody was told of that movie. A file that something else puts at an output stays, after a kill and after a cancel alike, whether it came while the export ran or since, but in two short moments. The engine looks at an output just before it moves a file there or removes one, and the system has no call that does both at once, so a file put there between the two is lost. And a Content-Aware Fill writes its frames in place, so a file put at one of them goes as the frame would until the engine has looked at the frames, as the fill ends. What the start removed:

```swift
let stopped = try engine.recovery().removed
```

The sample reads this at start and offers to export again: the movie the killed export was writing is gone, so the app's job after `start` is to offer a retry, not to look for the file.

Where files stood at the outputs, a kill at any moment, one while thousands of frames move among them, leaves each of them the earlier file or the new one, whole, and `recovery()` names it among `untouched`. Whatever EffectCraft's exporter keeps for itself while it renders lies in the export's folder and goes with it. The journal names each file just before it moves, and holds 16 MiB, so a sequence of more than some 100,000 frames, or fewer where their paths are long or they replace earlier frames, is refused before it renders, with `Io` (`IoException` on Android). The start touches nothing the journal does not list, so it leaves a folder or a file of such a name that no export made.

An output that cannot be replaced is refused before it renders, that of a later output module or segment as its turn comes. A folder at an output or at its render log, a link there that leads to no file, or an output the app cannot look at because it may not search or read the folder, ends the whole export with `Io`, and no item of a queue renders. The others fail their own item alone: a file the app may not write, an output in a folder the app may not write in or below one it may not read, and a link to a file, unless the request sets `allowMissing`, which replaces the file the link leads to. No finished file can be moved into a folder the app may not write in, so an export never writes over a file there, as the command line can. A render log that cannot be written fails nothing, and one over a link to a file is such a log: the item renders without it, and the link and that file stay as they were. An output that something else changes while the item renders is not replaced, and fails the item, a link that has come to lead to another file among them. With Skip Existing Files (`skipExisting`) a frame that is there is kept, in a folder the app may not write in too; one that has gone by the time the others are drawn, or is no file any more, fails the item, since the sequence would lack it. A file that has other names, hard links, is replaced at the output alone, and the other names keep it as it was. The new file has the earlier one's permissions and nothing else of it, so what the app set on that file alone, such as its exclusion from backups, the app sets again.

An export that fails or is stopped before its first file moves leaves every output as it was. The frames of a sequence then move one after another, in their order, each whole but not all in one moment. Where the disk refuses one of them, or something else changes its output just then, the item fails with the frames before it at their outputs: those that took an earlier frame's place stay, and those where nothing stood are deleted as the export ends. The error names the output that was not reached, and it and every frame after it are as they were. So a failed export over an earlier sequence can leave new frames beside earlier ones; exporting it again without Skip Existing Files, which would keep them all, makes them of one export again. A stop that comes once the first file has moved lets the others follow.

The earlier files stay until the new ones are whole, so an export over them needs room on the disk for both, a sequence for every frame of the two. The segments of a sequence and the output modules of an item move one after another, each as it is done, so an export stopped part way over earlier segments leaves new ones beside them, every file whole. The hidden folder is there while the export runs, and after a kill until the next start, or for good where the folder it lies in is moved away meanwhile, so an app that shows what is in the output's folder leaves out the names that begin with `.craftbridge-export-`.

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

A service is still killable — low memory ends even foreground services on small phones, and its timeout makes the service a foreground service no more. The engine's journal is the same on Android: the next start of the engine removes the folder the movie was growing in and reports it through `engine.core.recovery()`, as [the journal's paragraphs](#ios-continued-processing-and-the-journal) say. Postcard Studio for Android does not read that report; it deletes the movie it is about to write before every export (`movie.delete()`, in the service's `exportCard`), and the user taps Export again.

## Two engines, one folder

One engine runs its exports one after another. An app with two documents open has two engines, and their exports can run at the same time where the phone has memory for both, into one folder too, since each renders in a folder of its own; where it has not, the later one waits for the other to end. Two engines that share a config folder share the export journal, so an export to the very file the other is writing is refused with `Io` (`IoException` on Android), which names the file. Engines with config folders of their own know nothing of each other's files, so never have two of them write one file at a time.

EffectCraft's exporter locks the folder it writes in, with a `flock`, and that is the export's own. So an export takes no lock on the output's folder, and one the app's own code holds there keeps no export out.

## Cross-checks

On iOS the continued processing task is asked for at the user's tap, and on Android the service is started from the tap too: a request made once the app has left the foreground is refused by iOS, and by Android from Android 12. The engine's own contract is the same on both: `progress` is the only clock to trust, cancelling the job (or the coroutine or task that awaits it) is the only stop, and a movie at the output is whole — a stopped export's files are deleted as it stops, and a killed one's at the next start.

# Integrating CraftBridge into an Android app

CraftBridge is an Android SDK that puts EffectCraft's rendering engine, made by the ArtCraft team, inside an app. One engine holds one document and takes the commands the desktop app's engine takes, bar those the phone's confined engine refuses, every command that runs a script among them; the SDK wraps them in Kotlin calls that suspend and throw `CraftException`. Every Kotlin block in this guide is a run of lines of a file the Postcard Studio sample under `android/samples/postcard-studio` compiles: the app's own code wherever the app makes the call, and `GuideSnippets.kt`, in the sample's debug source set alone, for the few calls the app never makes. The gate builds the sample against the SDK and refuses a guide block that is no such run, so what you read here builds.

The sample runs the whole loop for a birthday card: open a template, fill its two controls, preview the card, export an MP4. This guide follows the same order. For exports that must survive the app leaving the foreground, see [background-exports.md](background-exports.md); for every command and key, see the [generated command reference](generated/commands.md).

## What you need

- `minSdk` 29 (Android 10) or later; compile against SDK 37.
- Kotlin with coroutine support: the engine's calls are `suspend` functions, called from your coroutine scope.
- The `:core` and `:effects` modules of this repository's Gradle build, `android/sdk`. Until releases are published, an app takes that build as the sample does, as an included build that answers the SDK's Maven coordinates with its own modules, once `tools/build-android.sh` has built the native library into the module that packages it, which git never holds:

```gradle.kts
// settings.gradle.kts, for an app that vendors the repository:
includeBuild("vendor/craftbridge/android/sdk") {
    dependencySubstitution {
        substitute(module("io.github.christopherlinnett.craftbridge:core")).using(project(":core"))
        substitute(module("io.github.christopherlinnett.craftbridge:effects")).using(project(":effects"))
    }
}
```

```gradle.kts
// the app module's dependencies:
implementation("io.github.christopherlinnett.craftbridge:effects")
```

`:core` is the universal half — folders, JSON values, errors, preview and export plumbing. `:effects` is the EffectCraft plugin: the commands, templates, and the app-facing `EffectsEngine`. An app depends on `:effects`, which carries `:core` and the native library with it. The sample also includes the repository's own convention plugins, `android/sdk/build-logic`, which hold its code to the SDK's own checks; an app needs none of them.

## Start the engine

One engine per document, started when the app needs it and shut down when the last user of it is done. `EffectsEngine.start` proves it can write where the folders point and loads what they hold — fonts, models, staged copies — and removes whatever an export the system stopped last time left behind (see [background-exports.md](background-exports.md)). It is no `suspend` function: it waits for all of that, so call it from an IO context, never the main thread. The sample opens its one engine and card once, through `OpenedOnce`, which copies the template out of the app, starts the engine, opens the card in it, and ends the engine again when the card does not open:

```kotlin
private val opened =
    OpenedOnce(
        template = { birthdayCardTemplate(context) },
        start = { EffectsEngine.start(context) },
        open = { engine: EffectsEngine, template: File -> engine.templates.open(template.path) },
        shutDown = { engine: EffectsEngine -> engine.shutDown() },
        onEndFailure = { _: EffectsEngine, failure: Exception ->
            Log.w(LOG_TAG, "an engine whose card did not open could not be ended", failure)
        },
    )
```

and every call the app makes reaches the card through one door, which does that work on the IO threads:

```kotlin
private suspend fun card(): Opened<EffectsEngine, TemplateInstance> = withContext(Dispatchers.IO) { opened.get() }
```

The default `Folders.appDefault(context)` is the layout the SDK recommends: settings in the app's files, installed models and staged copies of imported media in the files Android keeps but never backs up, and what can be thrown away in the app's cache, which the system may empty. The start asks for the GPU unless `gpu` says otherwise, and throws `CraftException` rather than crashing on anything wrong with the folders.

### Plug-ins and extra fonts

WebAssembly plug-ins stay switched off until the app names the folder that holds them, so an app decides whether third-party effects run in it. Fonts join the phone's own families through `Folders.fonts`. `Folders` is a data class, so an app starts from `appDefault` and copies the two fields it wants:

```kotlin
fun startEngineWithPluginsAndFonts(context: Context): EffectsEngine {
    val folders =
        Folders.appDefault(context).copy(
            plugins = File(context.filesDir, "PlugIns").path,
            fonts = listOf(File(context.filesDir, "Fonts").path),
        )
    return EffectsEngine.start(context, folders = folders)
}
```

Everything the engine registers stays drawable for the process's life, fallback included; the `fonts` listing is what the app is shown (see [Fonts](#fonts)).

## Open a template

A `.ectemplate` file is a Craft document that names its editable controls. `templates.open` makes a live instance of one in the engine, from a file: the SDK hands the engine files, so a template the app ships among its assets is copied out to the app's files first, as the sample's `birthdayCardTemplate` does. Setting a control is one call — a text control takes a value, a media control a file:

```kotlin
/** Puts [name] on the card's Name control. */
suspend fun setName(name: String) {
    card().card.set(NAME_CONTROL, name.jsonValue)
}

/** Puts the picture at [photo] on the card's Photo control. */
suspend fun setPhoto(photo: File) {
    card().card.set(PHOTO_CONTROL, photo)
}
```

`TemplateInstance` carries `comp`, the composition the card plays in — everything downstream names it. A template written for families the phone lacks opens anyway, its `warnings` naming them; export and preview still run, drawing those faces with the fallback.

## Preview

`preview` draws one frame of the composition, at the moment it names, into a `Surface` the app owns — a `SurfaceView`'s or a `TextureView`'s. The first call attaches the surface, and the engine keeps it until the preview ends, so naming the same surface on every call costs no second attach; naming it again after a resize is how the resize reaches the frame. The sample's preview and its end:

```kotlin
suspend fun preview(
    surface: Surface,
    second: Double,
) {
    val studio = card()
    studio.engine.preview(surface, comp = studio.card.comp, time = second.seconds)
}

/** Lets the preview's surface go, when its view is. */
suspend fun endPreview() {
    opened.engine?.endPreview()
}
```

When the view goes, end the preview, and attach a fresh surface when it comes back — a draw onto a surface that has gone answers `GpuException`, and the next draw onto a fresh one draws again.

The preview shows the composition over black: bars drawn around a letterboxed frame, and a translucent layer of the composition, all reach the surface as opaque pixels. That is what a `SurfaceView` wants and what every attach that names no alpha writes. A surface whose window composites alpha itself — a `TextureView`'s, a Flutter `Texture`'s — can be asked at the attach to carry the composition's alpha instead: the core engine's `attachPreview(surface, alpha)` with `PreviewAlpha.PREMULTIPLIED` writes the frame's own alpha, premultiplied, which is the one reading those compositors take, and clears the letterbox bars transparent, so the composition shows over whatever the app draws behind it. That request is never answered with another picture: a surface that offers no alpha mode to carry premultiplied alpha refuses the attach with `GpuException`, naming the modes it looked for, and the app attaches it the default way instead. The choice belongs to the attach and is kept with the surface until it is detached or attached again: `holdsPreview(surface, alpha)` reports an attached surface under the alpha its attach asked for, and `holdsPreview(surface)` — what a call that previews the default way asks — answers no for a surface attached with the other alpha. So `preview(surface, …)` attaches such a surface afresh, over black: an app that attached its surface to carry alpha draws into it with the `preview` that names no surface. iOS needs no such request: its preview carries the composition's alpha already.

An app that draws the frames into a texture or buffer of its own asks the engine how big to make it: `previewRequest(width = …, height = …, comp = …, time = …)` takes the box in pixels, the composition (the active one when left out) and the moment, and answers a `PreviewRequest`. Its `request` is the `frame` request that draws the composition with its own alpha, as large as fits the box and never above the composition's own pixels, which the core's `frame` renders; `contentWidth` and `contentHeight` are the composition's pixel size, the size of the texture or buffer to draw it into; and `requestText` is `request` as the JSON text the engine wrote it in, which the core's `frame`, `frameBitmap`, `frameHardwareBuffer` and `present` take, and so the same text iOS answers for the same composition, moment and box. A box with a side below 1 throws `InvalidParamsException` naming the side, and a composition that is not there throws as `frame` throws it.

## Export

`export` renders the composition to a movie file, reporting progress as its frames are made, and returns when the movie is written — it is a call that waits, so a long export belongs to [the background recipe](background-exports.md). Cancel it by cancelling the coroutine that awaits it:

```kotlin
suspend fun exportMovie(
    movie: File,
    onProgress: ProgressHandler,
) {
    val studio = card()
    movie.parentFile?.mkdirs()
    studio.engine.export(
        request =
            mapOf<String, JSONValue>(
                "comp" to studio.card.comp,
                "output" to movie.path.jsonValue,
                "format" to "h264".jsonValue,
            ),
        onProgress = onProgress,
    )
}
```

`onProgress` hears frames done, frames total, and — when the engine can estimate it — the seconds left. A cancel that reaches the call while the export runs ends the call as a cancelled coroutine, even where the export had finished as the cancel came: the engine looks for the cancel once more as the export ends, and deletes the file. Only a failure of the engine's own stands, as the cause the cancel carries. A cancel that comes once the call has returned changes nothing. An export's output is a temporary path of the app's, in its own storage: render there, and once `export` has returned, do something with the file, usually move it to the gallery. A cancelled or failed export leaves no file of the item it stopped: the engine deletes what it had written before the call ends as a cancelled coroutine, or throws the export's own exception, unchanged. A file the disk would not let go of is named after that exception's message, or by an `IoException` in place of the cancellation, and the engine's next start deletes it. One the system kills leaves its partial movie until the engine's next start removes it ([background-exports.md](background-exports.md)). So a file at the output means a finished render. Nothing protects a file that was already there: the export replaces it, and a failure after it began writing there deletes it, while a file it never reached stays as it was. A queue that fails at one item still renders the others, and a queue that is cancelled has finished the items before the one it stopped: either keeps the files of those that finished, and `renderQueue.list` gives each item's `status` and, for a `Done` one, its `last_output`. A single export that is cancelled leaves no file, and an export that panics keeps none of its files. One instant is outside the engine's reach: a cancel that comes after the engine has settled a finished export, while its answer is on its way to the coroutine, still ends the call as cancelled, and the finished file stays. So an app that cancels an export removes the file at its output path, if there is one, once the call has ended.

## Commands without a wrapper

EffectCraft's desktop runs scripts; the phone build never does — the confined engine refuses every command that runs one. What an app does instead is run the engine's calls in succession: `exec` sends one command by its id, and `run` sends a list:

```kotlin
suspend fun addTitle(
    engine: EffectsEngine,
    comp: JSONValue,
    title: String,
): JSONValue = engine.exec("essential.addText", mapOf("comp" to comp, "text" to title.jsonValue))
```

```kotlin
suspend fun addTitleAndCaption(
    engine: EffectsEngine,
    comp: JSONValue,
    title: String,
    caption: String,
): JSONValue =
    engine.run(
        listOf(
            RunStep(command = "essential.addText", params = mapOf("comp" to comp, "text" to title.jsonValue)),
            RunStep(command = "essential.addText", params = mapOf("comp" to comp, "text" to caption.jsonValue)),
        ),
    )
```

`run` reads every step before it runs the first, so a malformed step anywhere runs none of them; it then runs the steps in order and stops at the first that fails, throwing `CommandFailedException` naming that step, while the steps before it keep what they did. Values in and out are `JSONValue`, whose cases mirror JSON; `"text".jsonValue` and `number.jsonValue` lift Kotlin values into it. The [command reference](generated/commands.md) lists every command with its keys, types and requiredness.

## Opening a project

An opening checks the project's media before it answers. A Craft document names each of its media — every video, image, audio and sequence — by a full path, and an app's own folder for its files can move: Android documents the path an app's files live at as one that can change once the app moves to adopted storage. So a project opened after such a move can name its media where they no longer lie, and before a call that is one opening answers — the typed calls, `exec`, a `run`'s single opening step, an MCP line's `open_project` and `execute_command` alike — EffectCraft's own footage check has run through to its end. The wait is local file reads and nothing else, and nothing of the check crosses a network. Where the project saved a medium's size, the check only asks whether its file lies where the project names it, and opens none of those media at all; a medium the project saved without its size is probed: its whole file is read, and that reading decodes some still formats outright — a multi-layer OpenEXR the plain decoder will not open has its channels decoded and a picture made of them before its size stands. Every check reads only inside the folders the app may read, whichever call runs it — an opening's, or the app's own waited one below — its probe of a 3D model included, which reads the files the model names beside itself (a buffer, a material, a texture): one inside those folders is read, so the model's metadata is whole; one outside them is not read at all and counts as not there, so a model that cannot be read without it is left as the project saved it. Its presence is asked where the project names it, and a moved one is found again under the project's folder like every other medium. That holds for the checks only: an import of a model, and a render of one, read the files it names where they lie, as EffectCraft does. At a fixture of sixty-four media whose sizes the project had saved, the look costs an opening about a millisecond when every medium lies where it is named, and about eight when every one has gone and is searched for under the project's folder and marked; the opening's own reading of that project, at about three milliseconds, is of the same order. A probe costs what the whole file it reads costs to read, with the files a model names, and where a decoder runs, more.

A call that runs several commands as one — a `run`, an `engine.batch`, the MCP `batch` and `command_batch` tools, a whole `replay` script — cannot answer in the middle of its steps, so it checks once, after them all, and only when the project it leaves open came from its own latest `file.open` that stands, a `replay`'s start line among them, of the very file the session then stands at. The engine marks no command as one that replaces the project, so the call knows that only when that opening was the last command it ran, or when the engine's count of replacements moved by the call's own openings and nothing else. It reads each command by how that command ended, never by how the whole call did: a `run` step by the engine's own answer for it, a `command_batch` row by its own `ok`, an `engine.batch` by the step its error names — or, when its answer names no step, by its rollback, an atomic batch rolling back every step it lists and a non-atomic one keeping what it ran — and a script line by its own entry in the replay's report. So a failed call that kept its opening is checked as one that answered well — a `command_batch` stopped at a failing row, a script line that failed after its opening, an `engine.batch` with `atomic` false, a `run` stopped at a step after its opening — and so is a batch that starts a new project and then opens one as its last step, while an opening that failed, or that a failing atomic batch rolled back, gives the check no folder.

The call answers unchecked, searching no folder, when it saved the project to another file after its latest opening; when a command other than `file.open` replaced the project — a revert, the recent opening, a new project, a template — and the latest opening was not the last command it ran; when a failing atomic batch left the session at the file of the opening it rolled back; and when the replay's report does not show how a line ended. A script line's entry is the line's verdict, not its command's: a line with `expect_error: true` that is reported failed ran its command to its end, and is read so, but a line whose expected error text is not met, an `expect` line whose comparison is not met and a line that panicked are read as ending nowhere. A line that expected a batch to fail and did is read as a failed batch whose failing step the report dropped: an atomic one is recorded as rolling back every step it lists, refusal and all, exactly as its named-step twin, and a non-atomic one keeps its opening and stays as it is. What is read as ending nowhere leaves the media as the project holds them, a miss but a safe one, where a search could look in a folder the project was not opened from; how an app runs the check again, or opens the project again, is below. An explicit `footage.check` the app waits for is refused whenever the session stands at the file a rolled-back opening left, before it searches anything: it answers that it searched nothing, and names what makes it run — the save-as below, which gives the session the file the open document was written to.

The check searches the opened project's own folder and no other. A medium whose saved path lies outside the folders the app may read is not looked at where it is named: such a medium is found only by the tail of its saved path matching a file under the project's own folder — which the app may read, being where the project itself lies — and is then relinked to that copy, the named place outside left unread. Within the project's folder the check tries that tail as the medium's own name, then with one, two and three of the folders ahead of it, longest first. A medium saved as `/old/card/media/holidays/clip.mp4`, a project now at `/new/card/card.ecproj`, is found at `/new/card/media/holidays/clip.mp4`; but a medium that lies under the project's folder deeper than the last four parts of its saved path spell — more than three folders ahead of its name — is not looked for, and shows missing, as does every medium that is simply gone. Only the media themselves are looked for: a proxy, the stand-in an item can render from in place of its medium, is never searched for under the project's folder, so one whose saved path is gone is marked missing even where a file with the same tail lies there.

The check is nothing to the opening's answer: the opening answers its own command whether or not the check ran and however it ended. A finished check says `done` in the job log (`jobs.list`); a check that ended without finishing leaves its findings unwritten and a row in the log saying so, and the media answer as they did when the project opened — which is as the project holds them, since a medium nobody has checked yet answers `missing` false and names the old places whatever the disk holds. No row of that log, though, shows which project it checked, so no row confirms the open project, none above the rest least of all: its rows outlive the opening that wrote them, and the number in their `id`s gives order only — one past the last job the session started, openings included — so a row standing above every row read before the call is as likely a check the call ran over another project, or a check another request wrote after the opening, as a check of the project now open; and a project naming no media leaves no row however its check ended. Reads and edits after an opening run no second check. So an app that builds on the relinked paths or the `missing` flags takes no row for proof: when it needs certainty about the project open, whatever the log held, it runs the engine's own `footage.check` and waits for it, as an opening does: `engine.footage.check(wait = true.jsonValue)`. That call's own answer is the check's own counts: `checked`, how many media it looked at, `missing`, how many it marks missing, and `probed`, how many it read metadata for — and `relinked`, how many it found in the project's folder again, standing in the answer only when it found any; a check that ends without finishing answers an error where those counts stand, and writes nothing of its findings. When the check is the whole call — an `exec`, a typed call, or one step of a `run` — the answer also names `projectEpoch`, the identity every other read of the document's state is answered with, and `projectPath`, the file the session stands at, whose folder the check searched, or null for a project never saved: the counts describe the project the session stands at when the check ends, in the folder of that file, and a save-as keeps the identity while it moves the file. A check that is only one step of a call that answers once for all of its steps, an `engine.batch` among them, is answered inside that call's own answer instead, which names neither, and a caller of such a nested check has the counts alone to go by. So an app that waits for a check at a later call than the opening it follows compares both against its own last read before it takes the counts for its project: `projectEpoch` against the identity its ids came with, and `projectPath` against the file it opened or last saved to. It searches the folder of the file the session stands at, so a project a call left at another project's file — a failing atomic batch that opened that file — is saved instead of opened again: the rollback restored the open document with the edits the call had left unsaved before it, and opening the previous file would read the saved copy and lose exactly those. The one recovery is one decision, made by where the project's own file stands: by default a save-as to a new file in a folder the app can write, and from then on the project treats that file as its own — the only shape the recovery takes for a project that came from the app's read-only bundle, or one never saved at all, which has no file of its own, and for a never-saved project it is also how it first gets one. The save goes over the project's own file, writing the open document back to where it came from and standing the session there again, only under the platform's own file coordination, held so that it keeps every other writer off the file from before the comparison through the end of the save; without that hold the recovery keeps its default, the new file. A record of the file's size and modification time, taken at opening and compared just before the save, is no such hold: it can say only that the file has not changed between the record and the comparison — a sign of a clash when it does differ, which the app may show the user, and never proof that writing over the file is safe, because a writer that hold never covered can still save between the comparison and the save, and the comparison will have passed by then. CraftBridge makes no such check and holds no coordination: `file.saveAs` takes a path, not an expected revision, and neither the confinement nor the footage check looks at what the destination holds, so a save-as over a file another writer saved after the app opened it overwrites that newer version. A recovery holds the session's project as well as the destination file: from the app's last read of the project's identity until the save has ended, nothing else may replace the project — no other holder of the session may run an opening, a new project or a revert — because a save writes whatever document is open when it runs, and an identity that mismatches afterwards is a discovery, not a protection; CraftBridge enforces none of this. Either save stands the session at the file it wrote — the save over the project's own file included, which moves neither file nor identity and whose own success releases the refusal — so the next check searches that file's folder and names it; and either asks nothing of the project's media, which keep naming the places they were named at: a medium lying where it is named answers present from the new folder as from the old, and one that no longer lies there stays missing until a check finds a like-named file where its saved path's tail leads within the folder that check searches — the new file's folder after a save-as — which is why an app reads a fresh check after either save instead of leaning on the opening's older answer. This one recovery serves a project with nothing unsaved as well, losing nothing either way: over its own file the save only rewrites what that file already holds, and to a new file it carries the very document that file holds. What a finished check leaves is light: it adds no undo step, and a clean project stays clean, while one the call left with unsaved changes keeps them. It needs no second call to wait for: the check waits inside the opening because a phone has no event loop to poll a background one.

## Project identity

An id — a composition's, a layer's, a property's — starts again from the first one when the engine replaces the project: opening a file, even the one already open, starting or closing a project, reverting to the saved file, the recent opening, a template made new and a tutorial step that opens a project are replacements, and none can be told from an edit by anything else about the reply. So every reply that reads the document's state answers the project's identity beside the document it describes: `projectEpoch`, one number EffectCraft counts its replacements with, sits beside what `info` answers and beside the trees `props` and `get` answer, through the engine's typed calls and through its generic door alike. It holds one value for a project's life — through saves and saves-as, undos, redos, moves through the history and a purged history — and takes a new value at every replacement and at nothing else, so one number compared says whether the ids an app holds still describe the open project. A call refused before it reached the engine replaced nothing: a refusal answers with the same identity as the read before it.

## Big replies

A reply can be answered where it lies, instead of copied: `Engine.requestToNative` asks one command the
way `request` does — its `method` by name and its `params` as JSON text — and answers the reply's UTF-8
in native memory, as a `NativeReply`: `size()` bytes beginning at `address()`, which no heap of yours holds
the whole of. Read them where they lie — with JNA, `Pointer(reply.address().toLong()).getByteBuffer(0,
reply.size().toLong())` gives them as they stand — and ask it only of commands whose reply your code
carries onward as native memory, since nothing about it is a Kotlin string until you make one, and
making one defeats the door. A `ByteBuffer` holds at most `Int.MAX_VALUE` bytes, so a reply larger than
that is refused with `InvalidParamsException`, in the same words `request` refuses it with.

Who frees the reply, and how, is one rule, and it is this: the `NativeReply` a call returns is yours,
and you free it exactly once, by calling `close` — or at the end of a `use` block — when you are done
with its bytes; a `close` after the first frees nothing again. Finish with the bytes before you close
it: once it is closed, `address()` and `size()` throw, and the memory they named may already belong to
the next allocation. Hand a reply on to a caller that cannot finish reading while yours is open as the
`NativeReply` itself, never as a view of its bytes: the reply is what owns them, so whoever holds it last
is whoever closes it, and a view — a `ByteBuffer`, a `Pointer` — keeps nothing alive and is good only
until its reply is closed. A call that throws — the engine's refusal, a shut-down engine, or a cancel of its
coroutine, which ends it as a cancelled `request` ends — has freed its reply before it throws, so
nothing is left for you to free. A reply you never close is freed only once the garbage collector
finds it, which may be long after the memory was needed elsewhere. This section is the rule's one
statement; elsewhere one sentence names it.

## Fonts

`text.fonts` lists the families the engine has registered — the phone's own from the system's font folder, the ones the app bundles in `Folders.fonts`, and the engine's own — with a `count`:

```kotlin
suspend fun faceListing(engine: EffectsEngine): JSONValue = engine.text.fonts()
```

On Android the listing passes through as the engine composes it; iOS trims the same call to the faces its app should offer (see the [iOS guide](integration-ios.md#fonts)). Every registered face stays drawable through fallback whatever the listing shows.

## Errors

Everything the engine can refuse you with is a `CraftException`: bad parameters (`InvalidParamsException`), a command that failed (`CommandFailedException`, naming the step of a `run`), a missing item (`NotFoundException`), something this phone or build cannot do (`UnsupportedException`), disk trouble (`IoException`), GPU trouble (`GpuException`), and `InternalErrorException` for anything else — never a crash. A call stopped from elsewhere, as by `shutDown`, answers `CancelledException`; a call whose own coroutine was cancelled ends as that cancel, a `CancellationException` whose cause is the engine's answer, so the scope it runs in reads it as the cancel it is. Each exception's `message` is the engine's own words. The sample's export service tells a stopped export from a failed one:

```kotlin
} catch (stopped: CancellationException) {
    host.exportIs(ExportState.Stopped)
    throw stopped
} catch (failure: CraftException) {
    host.exportIs(ExportState.Failed(failure.message.orEmpty()))
```

## When the app leaves the foreground

An export longer than a few seconds needs a foreground service on Android — and, beside it, a partial wake lock: a service keeps the process alive but not the CPU awake. [background-exports.md](background-exports.md) holds the recipe.

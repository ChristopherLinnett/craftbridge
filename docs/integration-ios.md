# Integrating CraftBridge into an iOS app

CraftBridge is a Swift SDK that puts EffectCraft's rendering engine, made by the ArtCraft team, inside an iOS app. One engine holds one document and takes the commands the desktop app's engine takes, bar those the phone's confined engine refuses, every command that runs a script among them; the SDK wraps them in Swift calls that throw `CraftError` and report progress as they go. Every Swift block in this guide is a run of lines of a file the Postcard Studio sample under `ios/samples/PostcardStudio` compiles: the app's own code wherever the app makes the call, and `GuideSnippets.swift`, compiled into the sample's Debug build alone, for the few calls the app never makes. The gate builds the sample against the SDK and refuses a guide block that is no such run, so what you read here builds.

The sample runs the whole loop for a birthday card: open a template, fill its two controls, preview the card, export an MP4. This guide follows the same order. For exports that must survive the app leaving the foreground, see [background-exports.md](background-exports.md); for every command and key, see the [generated command reference](generated/commands.md).

## What you need

- iOS 17.0 or later — the package declares `.iOS(.v17)` and the sample targets it.
- Swift 6 language mode, an app that adopts structured concurrency — every engine call is `async throws`.
- The `CraftBridge` package, `ios/sdk`. Until releases are published an app takes it from this repository by its path, as the sample does, once `tools/build-xcframework.sh` has built the native library into the XCFramework the package's binary target links, which git never holds:

```text
// Package.swift, or the Xcode project's package list, for an app that vendors the repository:
.package(path: "vendor/craftbridge/ios/sdk")
// and then, for the target that renders (a path package is named by its folder):
.product(name: "CraftBridge", package: "sdk"),
.product(name: "CraftBridgeEffects", package: "sdk"),
```

`CraftBridge` is the universal core — folders, JSON values, errors, preview and export plumbing. `CraftBridgeEffects` is the EffectCraft plugin: the commands, templates, and the app-facing `EffectsEngine`. An app that renders links both and imports both, as the sample does: `Folders`, `JSONValue` and `CraftError` are the core's, and the plugin does not re-export them.

## Start the engine

One engine per document, started when the app needs it and shut down when the last user of it is done. `start` proves it can write where the folders point, loads what they hold — fonts, models, staged copies — and removes whatever an export the system stopped last time left behind (see [background-exports.md](background-exports.md)). The sample starts its engine in `Studio.start()`:

```swift
let engine = try await EffectsEngine.start(folders: .appDefault, gpu: .preferred)
```

`Folders.appDefault` is the layout the SDK recommends: settings, installed models and staged copies of imported media under `Library/Application Support/CraftBridge`, and what can be thrown away under `Library/Caches/CraftBridge`, which iOS may empty. `gpu: .preferred` asks for the GPU, and `.cpuOnly` for none. The call throws a `CraftError` rather than crashing on anything wrong with the folders — a full disk is `CraftError.Io`.

When the app is done with the engine, `shutDown` ends it. Postcard Studio keeps its one engine for as long as it runs, so the call is one of the snippets:

```swift
func end(_ engine: EffectsEngine) async throws {
    try await engine.shutDown()
}
```

It answers once the engine has stopped. An export still running is stopped first, as `cancel()` stops one, and its `result` throws `CraftError.Cancelled`; the preview goes with the engine; and every call made after it throws `CraftError.Internal`, whose words say the engine is closed, bar `recovery()`, which still tells what the start cleaned up. Shutting down twice is not an error.

### Plug-ins and extra fonts

WebAssembly plug-ins stay switched off until the app names the folder that holds them, so an app decides whether third-party effects run in it:

```swift
func startEngineAllowingPlugins(in folder: String) async throws -> EffectsEngine {
    let folders = Folders.appDefault.allowingPlugins(in: folder)
    return try await EffectsEngine.start(folders: folders, gpu: .preferred)
}
```

The folder is named inside the app bundle: on iOS the engine loads a plug-in from no folder but one the app bundles. Fonts work the same way: the phone's own families are always registered, and whatever folder you add to `Folders.fonts` joins them. The SDK's bundled faces — the Noto Sans SC and Noto Sans TC subsets in `rust/effects/craftbridge-effects/assets/fonts`, with their licence — reach an app the same way, as a folder it bundles and names here:

```swift
func startEngineWithFonts(_ fonts: URL) async throws -> EffectsEngine {
    var folders = Folders.appDefault
    folders.fonts = [fonts.path]
    return try await EffectsEngine.start(folders: folders, gpu: .preferred)
}
```

Every face ever registered stays drawable for the process's life — fallback included; what the `fonts` listing shows is trimmed to what an app should offer (see [Fonts](#fonts)).

## Open a template

A `.ectemplate` file is a Craft document that names its editable controls. `templates.open` makes a live instance of one in the engine; the sample opens the Birthday Card its bundle carries:

```swift
guard let template = Bundle.main.url(forResource: "Birthday Card", withExtension: "ectemplate") else {
    throw StudioError.templateMissing
}
card = try await engine.templates.open(template)
```

Setting a control is one call: a text control takes a value, a media control a file. The sample sets each control again only when it has changed:

```swift
if appliedName != name {
    try await card.set("Name", .string(name))
    appliedName = name
}
if let photo, appliedPhoto != photo {
    try await card.set("Photo", media: photo)
    appliedPhoto = photo
}
```

`TemplateInstance` carries `comp`, the composition the card plays in — everything downstream names it. A template written for families the phone lacks opens anyway, its `warnings` naming them; export and preview still run, drawing those faces with the fallback.

## Preview

`preview` draws one frame of the composition, at the moment it names, into a `CAMetalLayer` the app owns, on the main actor. The first call attaches the layer, and the engine keeps it until the preview ends, so naming the same layer on every call costs no second attach. The sample draws the card whenever a control or the moment shown changes:

```swift
if let layer = previewLayer {
    try await engine.preview(card.comp, into: layer, at: .seconds(time))
}
```

When the view goes, end the preview, and attach a fresh layer when it comes back. Postcard Studio's one screen never goes, so the call is one of the snippets:

```swift
@MainActor
func stopPreview(_ engine: EffectsEngine) async throws {
    try await engine.endPreview()
}
```

By default the engine also lets its layer go when the app enters the background, and the next `preview` attaches it again (see [background-exports.md](background-exports.md)).

An app that draws the frames into a texture or buffer of its own asks the engine how big to make it: `previewRequest(_:at:width:height:)` takes the box in pixels, the composition (the active one when left out) and the moment, and answers a `PreviewRequest`. Its `request` is the `frame` request that draws the composition with its own alpha, as large as fits the box and never above the composition's own pixels, which `frame(params:format:)` renders; `contentWidth` and `contentHeight` are the composition's pixel size, the size of the texture or buffer to draw it into; and `requestText` is `request` as the JSON text the engine wrote it in, which `frameJSON(params:format:)` takes, and so the same text Android answers for the same composition, moment and box. A box with a side below 1 throws `CraftError.InvalidParams` naming the side, and a composition that is not there throws as `frame` throws it.

## Export

`export` starts a render of the composition to a movie file and answers an `ExportJob` at once — starting an export is never a wait. The sample's export, in `ExportRecipe.swift`, asks for the hardware video encoder where the phone has one through the `hardware` extra, and hands each progress report both to the system's background task and to the screen:

```swift
job = try await engine.export(
    comp, to: movie, format: .h264,
    progress: { done, total, _ in
        Task { @MainActor in
            systemTask?.report(done: done, total: total)
            if total > 0 { progress(Double(done) / Double(total)) }
        }
    },
    extra: ["hardware": true])
```

`progress` hears frames done, frames total, and — when the engine can estimate it — the seconds left. The job's `result` is the export's answer, awaited for as long as the export runs; cancelling the task that awaits it cancels the export:

```swift
_ = try await job.result
```

`cancel()` stops the job from anywhere, at the export's next progress report; the sample's stop also covers an export still starting:

```swift
static func cancel() {
    stopAsked = true
    running?.cancel()
}
```

A cancel that reaches the job while the export runs ends it cancelled, so that `result` throws `CraftError.Cancelled`, even where the export had finished as the cancel came: the engine looks for the cancel once more as the export ends, and deletes the file. Only a failure of the engine's own stands, and `result` throws it. A cancel that comes once the job has its answer changes nothing.

An export's output is a temporary path of the app's, in its own storage: render there, and once `result` has answered, do something with the file, usually move it to the photo library. A stopped or failed export leaves no file of the item it stopped: the engine deletes what it had written before `result` throws `CraftError.Cancelled`, or the export's own error, unchanged. A file the disk would not let go of is named after that error's message, or by a `CraftError.Io` in place of `Cancelled`, and the engine's next `start` deletes it. One the system kills leaves its partial movie until the engine's next `start` removes it ([background-exports.md](background-exports.md)). So a file at the output means a finished render. Nothing protects a file that was already there: the export replaces it, and a failure after it began writing there deletes it, while a file it never reached stays as it was. A queue that fails at one item still renders the others, and a queue that is stopped has finished the items before the one it stopped: either keeps the files of those that finished, and `renderQueue.list` gives each item's `status` and, for a `Done` one, its `last_output`. A single export that is stopped leaves no file, and an export that panics keeps none of its files. One instant is outside the engine's reach: a cancel that comes after the engine has settled a finished export, while its answer is on its way to the job, still ends the job cancelled, and the finished file stays. So an app that cancels an export removes the file at its output path, if there is one, once `result` has thrown.

## Commands without a wrapper

EffectCraft's desktop runs scripts; the phone build never does — the confined engine refuses every command that runs one. What an app does instead is run the engine's calls in succession: `exec` sends one command by its id, and `run` sends a list:

```swift
func addTitle(_ engine: EffectsEngine, to comp: ItemReference, title: String) async throws -> JSONValue {
    try await engine.exec("essential.addText", params: ["comp": comp.jsonValue, "text": .string(title)])
}
```

```swift
func addTitleAndCaption(
    _ engine: EffectsEngine,
    to comp: ItemReference,
    title: String,
    caption: String
) async throws -> JSONValue {
    try await engine.run([
        ("essential.addText", ["comp": comp.jsonValue, "text": .string(title)]),
        ("essential.addText", ["comp": comp.jsonValue, "text": .string(caption)]),
    ])
}
```

`run` reads every step before it runs the first, so a malformed step anywhere runs none of them; it then runs the steps in order and stops at the first that fails, throwing `CraftError.CommandFailed` naming that step, while the steps before it keep what they did. Values in and out are `JSONValue`, whose cases mirror JSON. The [command reference](generated/commands.md) lists every command with its keys, types and requiredness.

## The generic door, for a binding to another language

The typed calls are what an app uses: `exec`, `run`, `export`, `frame` and the rest name what each request takes, and the compiler checks what the app hands them. Under them sits a generic door of three calls on `EffectsEngine`, which a Swift app has no need of. It is for a binding to another language — a Flutter plugin, for one — which carries every engine call as a method's name with its parameters as JSON text, so that a method the engine gains reaches the other language with no new Swift. Each call has a form in JSON text, which a binding uses, and a form in `JSONValue`, which the typed calls are built on:

- `requestJSON(_:params:)`, and `request(_:_:)` beside it, send one request of the engine's method table and answer its reply;
- `jobJSON(_:params:progress:)`, and `job(_:_:progress:)`, start a method that reports progress, as `export` does, and answer its `ExportJob` at once;
- `frameJSON(params:format:)`, and `frame(params:format:)`, render one frame from the `frame` request's own keys and answer its bytes.

The engine answers each method at one of the three alone, so a binding sends a method through the door that answers it: `requestJSON` and `request` refuse a method that reports progress, and `frame`, with `CraftError.Unsupported`, whose words name the methods it does answer, and a job of a method that reports no progress ends in the same refusal. A binding keeps no list of methods for that: each call reaches it through the entry its caller chose by what it wants back, a reply, a job to watch and stop, or a frame, and a method sent through another door, like a method the engine does not have, is refused before anything runs.

A binding uses the text forms. The parameters reach the engine exactly as they were handed over, unparsed on the Swift side, and the reply comes back exactly as the engine wrote it, so a call the binding carries is one line through the door:

```swift
func forward(_ method: String, _ json: String, to engine: EffectsEngine) async throws -> String {
    try await engine.requestJSON(method, params: json)
}
```

A method that reports progress goes through `jobJSON`, which runs it under the engine's own background task as `export` runs ([background-exports.md](background-exports.md)), and the job's `resultJSON` is the method's reply as text:

```swift
func forward(
    _ method: String,
    _ json: String,
    to engine: EffectsEngine,
    progress: @escaping ProgressHandler
) async throws -> String {
    let job = try await engine.jobJSON(method, params: json, progress: progress)
    return try await job.resultJSON
}
```

and a frame through `frameJSON(params:format:)`, here as the bytes of a PNG:

```swift
func forwardFrame(_ json: String, to engine: EffectsEngine) async throws -> Data {
    try await engine.frameJSON(params: json, format: .png).data
}
```

A binding that draws the frame itself asks for rows of pixels and keeps what the door answers. The frame's type and its layout's are named from `CraftBridge`, as every type the engine's calls take or answer is — `PixelFormat`, `FrameBytes`, `GpuChoice`, and `Recovery` with its `RecoveryNote` — so a binding writes them in declarations of its own, with the two products imported and nothing else:

```swift
func forwardPixels(_ json: String, to engine: EffectsEngine) async throws -> FrameBytes {
    let layout: PixelFormat = .bgra8Premultiplied
    return try await engine.frameJSON(params: json, format: layout)
}
```

Text that is not JSON is refused by the engine, not by Swift: each text form throws `CraftError.InvalidParams` with the engine's own words, as Kotlin's `request`, `requestWithProgress` and `frame` do; a job's refusal is thrown by `resultJSON`, as every refusal of a job is. The `JSONValue` forms answer the same requests with the same errors, but a reply read into a `JSONValue` and written back is no longer what the engine wrote. A `JSONValue` holds every number as a `Double`, JSON's one number type as Swift reads it, so a whole number the engine wrote as `2.0` goes back as `2`, which a reader that tells the two apart, as Dart's does, holds as an `int` on iOS where Android gives it a `double`, and one past 2^53 would lose digits, though the engine answers none today; and it holds an object's fields in a dictionary, so keys the engine writes sorted go back in an order that changes from one process to the next. The text forms keep the engine's reply as it wrote it, which is why a binding uses them, and they build no tree of values for a reply, which a phone with little memory feels. On Android the same door is the core engine's, `EffectsEngine.core`: `request` and `requestWithProgress`, which take and answer JSON text, and `frame(params, format)`.

## Opening a project

An opening checks the project's media before it answers. A Craft document names each of its media — every video, image, audio and sequence — by a full path, and an app's own container can move: on iOS the path an app's container sits at changes at every update of the app. So a project opened after such a move can name its media where they no longer lie, and before a call that is one opening answers — the typed calls, `exec`, a `run`'s single opening step, an MCP line's `open_project` and `execute_command` alike — EffectCraft's own footage check has run through to its end. The wait is local file reads and nothing else, and nothing of the check crosses a network. Where the project saved a medium's size, the check only asks whether its file lies where the project names it, and opens none of those media at all; a medium the project saved without its size is probed: its whole file is read, and that reading decodes some still formats outright — a multi-layer OpenEXR the plain decoder will not open has its channels decoded and a picture made of them before its size stands. Every check reads only inside the folders the app may read, whichever call runs it — an opening's, or the app's own waited one below — its probe of a 3D model included, which reads the files the model names beside itself (a buffer, a material, a texture): one inside those folders is read, so the model's metadata is whole; one outside them is not read at all and counts as not there, so a model that cannot be read without it is left as the project saved it. Its presence is asked where the project names it, and a moved one is found again under the project's folder like every other medium. That holds for the checks only: an import of a model, and a render of one, read the files it names where they lie, as EffectCraft does. At a fixture of sixty-four media whose sizes the project had saved, the look costs an opening about a millisecond when every medium lies where it is named, and about eight when every one has gone and is searched for under the project's folder and marked; the opening's own reading of that project, at about three milliseconds, is of the same order. A probe costs what the whole file it reads costs to read, with the files a model names, and where a decoder runs, more.

A call that runs several commands as one — a `run`, an `engine.batch`, the MCP `batch` and `command_batch` tools, a whole `replay` script — cannot answer in the middle of its steps, so it checks once, after them all, and only when the project it leaves open came from its own latest `file.open` that stands, a `replay`'s start line among them, of the very file the session then stands at. The engine marks no command as one that replaces the project, so the call knows that only when that opening was the last command it ran, or when the engine's count of replacements moved by the call's own openings and nothing else. It reads each command by how that command ended, never by how the whole call did: a `run` step by the engine's own answer for it, a `command_batch` row by its own `ok`, an `engine.batch` by the step its error names — or, when its answer names no step, by its rollback, an atomic batch rolling back every step it lists and a non-atomic one keeping what it ran — and a script line by its own entry in the replay's report. So a failed call that kept its opening is checked as one that answered well — a `command_batch` stopped at a failing row, a script line that failed after its opening, an `engine.batch` with `atomic` false, a `run` stopped at a step after its opening — and so is a batch that starts a new project and then opens one as its last step, while an opening that failed, or that a failing atomic batch rolled back, gives the check no folder.

The call answers unchecked, searching no folder, when it saved the project to another file after its latest opening; when a command other than `file.open` replaced the project — a revert, the recent opening, a new project, a template — and the latest opening was not the last command it ran; when a failing atomic batch left the session at the file of the opening it rolled back; and when the replay's report does not show how a line ended. A script line's entry is the line's verdict, not its command's: a line with `expect_error: true` that is reported failed ran its command to its end, and is read so, but a line whose expected error text is not met, an `expect` line whose comparison is not met and a line that panicked are read as ending nowhere. A line that expected a batch to fail and did is read as a failed batch whose failing step the report dropped: an atomic one is recorded as rolling back every step it lists, refusal and all, exactly as its named-step twin, and a non-atomic one keeps its opening and stays as it is. What is read as ending nowhere leaves the media as the project holds them, a miss but a safe one, where a search could look in a folder the project was not opened from; how an app runs the check again, or opens the project again, is below. An explicit `footage.check` the app waits for is refused whenever the session stands at the file a rolled-back opening left, before it searches anything: it answers that it searched nothing, and names what makes it run — the save-as below, which gives the session the file the open document was written to.

The check searches the opened project's own folder and no other. A medium whose saved path lies outside the folders the app may read is not looked at where it is named: such a medium is found only by the tail of its saved path matching a file under the project's own folder — which the app may read, being where the project itself lies — and is then relinked to that copy, the named place outside left unread. Within the project's folder the check tries that tail as the medium's own name, then with one, two and three of the folders ahead of it, longest first. A medium saved as `/old/card/media/holidays/clip.mp4`, a project now at `/new/card/card.ecproj`, is found at `/new/card/media/holidays/clip.mp4`; but a medium that lies under the project's folder deeper than the last four parts of its saved path spell — more than three folders ahead of its name — is not looked for, and shows missing, as does every medium that is simply gone. Only the media themselves are looked for: a proxy, the stand-in an item can render from in place of its medium, is never searched for under the project's folder, so one whose saved path is gone is marked missing even where a file with the same tail lies there.

The check is nothing to the opening's answer: the opening answers its own command whether or not the check ran and however it ended. A finished check says `done` in the job log (`jobs.list`); a check that ended without finishing leaves its findings unwritten and a row in the log saying so, and the media answer as they did when the project opened — which is as the project holds them, since a medium nobody has checked yet answers `missing` false and names the old places whatever the disk holds. No row of that log, though, shows which project it checked, so no row confirms the open project, none above the rest least of all: its rows outlive the opening that wrote them, and the number in their `id`s gives order only — one past the last job the session started, openings included — so a row standing above every row read before the call is as likely a check the call ran over another project, or a check another request wrote after the opening, as a check of the project now open; and a project naming no media leaves no row however its check ended. Reads and edits after an opening run no second check. So an app that builds on the relinked paths or the `missing` flags takes no row for proof: when it needs certainty about the project open, whatever the log held, it runs the engine's own `footage.check` and waits for it, as an opening does: `try await engine.footage.check(wait: true)`. That call's own answer is the check's own counts: `checked`, how many media it looked at, `missing`, how many it marks missing, and `probed`, how many it read metadata for — and `relinked`, how many it found in the project's folder again, standing in the answer only when it found any; a check that ends without finishing answers an error where those counts stand, and writes nothing of its findings. When the check is the whole call — an `exec`, a typed call, or one step of a `run` — the answer also names `projectEpoch`, the identity every other read of the document's state is answered with, and `projectPath`, the file the session stands at, whose folder the check searched, or null for a project never saved: the counts describe the project the session stands at when the check ends, in the folder of that file, and a save-as keeps the identity while it moves the file. A check that is only one step of a call that answers once for all of its steps, an `engine.batch` among them, is answered inside that call's own answer instead, which names neither, and a caller of such a nested check has the counts alone to go by. So an app that waits for a check at a later call than the opening it follows compares both against its own last read before it takes the counts for its project: `projectEpoch` against the identity its ids came with, and `projectPath` against the file it opened or last saved to. It searches the folder of the file the session stands at, so a project a call left at another project's file — a failing atomic batch that opened that file — is saved instead of opened again: the rollback restored the open document with the edits the call had left unsaved before it, and opening the previous file would read the saved copy and lose exactly those. The one recovery is one decision, made by where the project's own file stands: by default a save-as to a new file in a folder the app can write, and from then on the project treats that file as its own — the only shape the recovery takes for a project that came from the app's read-only bundle, or one never saved at all, which has no file of its own, and for a never-saved project it is also how it first gets one. The save goes over the project's own file, writing the open document back to where it came from and standing the session there again, only under the platform's own file coordination, held so that it keeps every other writer off the file from before the comparison through the end of the save; without that hold the recovery keeps its default, the new file. A record of the file's size and modification time, taken at opening and compared just before the save, is no such hold: it can say only that the file has not changed between the record and the comparison — a sign of a clash when it does differ, which the app may show the user, and never proof that writing over the file is safe, because a writer that hold never covered can still save between the comparison and the save, and the comparison will have passed by then. CraftBridge makes no such check and holds no coordination: `file.saveAs` takes a path, not an expected revision, and neither the confinement nor the footage check looks at what the destination holds, so a save-as over a file another writer saved after the app opened it overwrites that newer version. A recovery holds the session's project as well as the destination file: from the app's last read of the project's identity until the save has ended, nothing else may replace the project — no other holder of the session may run an opening, a new project or a revert — because a save writes whatever document is open when it runs, and an identity that mismatches afterwards is a discovery, not a protection; CraftBridge enforces none of this. Either save stands the session at the file it wrote — the save over the project's own file included, which moves neither file nor identity and whose own success releases the refusal — so the next check searches that file's folder and names it; and either asks nothing of the project's media, which keep naming the places they were named at: a medium lying where it is named answers present from the new folder as from the old, and one that no longer lies there stays missing until a check finds a like-named file where its saved path's tail leads within the folder that check searches — the new file's folder after a save-as — which is why an app reads a fresh check after either save instead of leaning on the opening's older answer. This one recovery serves a project with nothing unsaved as well, losing nothing either way: over its own file the save only rewrites what that file already holds, and to a new file it carries the very document that file holds. What a finished check leaves is light: it adds no undo step, and a clean project stays clean, while one the call left with unsaved changes keeps them. It needs no second call to wait for: the check waits inside the opening because a phone has no event loop to poll a background one.

## Project identity

An id — a composition's, a layer's, a property's — starts again from the first one when the engine replaces the project: opening a file, even the one already open, starting or closing a project, reverting to the saved file, the recent opening, a template made new and a tutorial step that opens a project are replacements, and none can be told from an edit by anything else about the reply. So every reply that reads the document's state answers the project's identity beside the document it describes: `projectEpoch`, one number EffectCraft counts its replacements with, sits beside what `info` answers and beside the trees `props` and `get` answer, through the engine's typed calls and its generic door alike. It holds one value for a project's life — through saves and saves-as, undos, redos, moves through the history and a purged history — and takes a new value at every replacement and at nothing else, so one number compared says whether the ids an app holds still describe the open project. A call refused before it reached the engine replaced nothing: a refusal answers with the same identity as the read before it.

## Fonts

`text.fonts` lists the families the app may draw with: the phone's own and the ones in its `Folders.fonts`, and nothing else — each with its styles and an origin of `system` or `bundled`, and a `count`:

```swift
func faceCount(_ engine: EffectsEngine) async throws -> Int {
    let listing = try await engine.text.fonts()
    guard case .object(let fields) = listing, case .number(let count)? = fields["count"] else { return 0 }
    return Int(count)
}
```

Every listing that reaches the app is trimmed this way: `exec`'s, each `run` step's, and each `text.fonts` result an `engine.batch` answers. Only code inside EffectCraft's own dispatch sees the full registry — an `engine.batch` step that refers to an earlier step's listing by `$N`, and `replay`'s `expect` steps. Drawing may use any registered face through fallback, whatever the listing shows.

## Errors

Everything the engine can refuse you with is a `CraftError`: bad parameters (`InvalidParams`), a command that failed (`CommandFailed`, naming the step of a `run`), a missing item (`NotFound`), something this phone or build cannot do (`Unsupported`), a stopped export (`Cancelled`), disk trouble (`Io`), GPU trouble (`Gpu`), and `Internal` for anything else — never a crash. Each carries the engine's own words as its `errorDescription`. The sample tells a stopped export from a failed one:

```swift
} catch CraftError.Cancelled {
    stage = .ready
    note = "The export was stopped. Export again to make the card."
    refreshSoon()
} catch {
    stage = .failed(describe(error))
}
```

and shows the engine's words for anything else:

```swift
private func describe(_ error: any Error) -> String {
    error.localizedDescription
}
```

## When the app leaves the foreground

An export longer than a few seconds needs the platform's background machinery. For iOS — continued processing tasks on iOS 26, the engine's own background task on 17–25, and recovery from a kill — read [background-exports.md](background-exports.md).

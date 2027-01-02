# Integrating CraftBridge into an iOS app

CraftBridge is a Swift SDK that puts EffectCraft's rendering engine, made by the ArtCraft team, inside an iOS app. One engine holds one document and takes the commands the desktop app's engine takes, bar those the phone's confined engine refuses, every command that runs a script among them; the SDK wraps them in Swift calls that throw `CraftError` and report progress as they go. Every Swift block in this guide is a run of lines of a file the Postcard Studio sample under `ios/samples/PostcardStudio` compiles: the app's own code wherever the app makes the call, and `GuideSnippets.swift`, compiled into the sample's Debug build alone, for the few calls the app never makes. The gate builds the sample against the SDK and refuses a guide block that is no such run, so what you read here builds. A name in a block that the SDK does not have is the sample's own: take the file that defines it with the block, or write your own.

The sample runs the whole loop for a birthday card: open a template, fill its two controls, preview the card, export an MP4. This guide follows the same order. For exports that must survive the app leaving the foreground, see [background-exports.md](background-exports.md); for every command and key, see the [generated command reference](generated/commands.md).

## What you need

- iOS 17.0 or later — the package declares `.iOS(.v17)` and the sample targets it.
- Swift 6 language mode, an app that adopts structured concurrency — every engine call is `async throws`.
- For the simulator, a Mac with Apple silicon: the native library holds `arm64` alone, for the phone and for the simulator. A build for every simulator architecture, as Xcode makes for *Any iOS Simulator Device*, takes in `x86_64` and fails at its link with `found architecture 'arm64', required architecture 'x86_64'`. The app's own build settings leave it out: `EXCLUDED_ARCHS[sdk=iphonesimulator*] = x86_64`.
- The `CraftBridge` package, from one of two places. From a release, the README's [In an iOS app](../README.md#in-an-ios-app) has the lines, and nothing else in this guide differs. From source, for a commit between two releases, an app takes the package in `ios/sdk` by its path, as the sample does, once `tools/build-xcframework.sh` has built the native library into the XCFramework the package's binary target links, which git never holds. The README's [From source](../README.md#from-source) has the commands. Then:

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

The GPU starts beside the engine. On a freshly installed app iOS has its programs to compile, about 4 s of work on an iPhone 12 Pro; later starts take them from the system's cache. The engine answers calls meanwhile: `frame` and `preview` draw on the CPU, whose picture is the GPU's to within EffectCraft's own tolerance, and the engine moves to the GPU between two calls once it is ready, so an app starts the engine and shows its first preview without waiting for anything. An export waits for the GPU before its first frame, reporting no progress until then, and can be cancelled while it waits. What is asked behind it waits for it, as behind an export that runs ([When a preview call waits](#when-a-preview-call-waits)). Under the default background policy, an app that leaves for the background meanwhile gives its GPU up at once all the same: the export then renders on the CPU, and a preview that was still waiting behind it is refused with `.noDevice`. `info`, asked with `request("info", [:])`, says under `gpu` where the engine draws: `the GPU is starting; renders run on the CPU until it is ready`, then the adapter's name, or why the engine stays on the CPU. An app that reads it to tell whether the phone has a GPU asks again while it says that the GPU is starting. A GPU that fails to start leaves the engine on the CPU until a `resumeGpu` has it try again. The previews go on all the same, drawn on the CPU. If the GPU device itself was lost meanwhile, its layers and buffers went with it, and the engine has another to show on once a preview asks for it: the next `preview` attaches its layer again by itself, and an app attaches each slot's again, as after a return from the background.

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

The card names its instance by the identity the engine gave it, and asks nothing before a `set`. An open answers the instance in the project the engine opened it in: the engine runs calls in the order it receives them, so an open that runs after a call that replaced the project opens in the replacement, and its card names the instance made there. Once the instance has gone — its project replaced, or an undo, a history jump or a delete removed it — every `set` is refused as `CraftError.NotFound`, in the engine's words, and changes nothing. A template with no control an instance can set opens with no identity, and a `set` on it is refused as `CraftError.NotFound`, as a control the card lacks is.

## Preview

`preview` draws one frame of the composition, at the moment it names, into a `CAMetalLayer` the app owns, on the main actor. The first call attaches the layer, and the engine keeps it until the preview ends, so naming the same layer on every call costs no second attach. The sample draws the card whenever a control or the moment shown changes:

```swift
if let layer = previewLayer {
    try await engine.preview(card.comp, into: layer, at: .seconds(time))
}
```

An app that counts the frames its layer showed, not the frames it asked for, calls `previewShown(_:into:at:turn:)` instead: it draws the same frame and answers `Presented.shown` when the layer took the frame and queued it for display, and `Presented.skipped` when it took none, as with a layer that has no size, a wait on the platform that gave up after the engine's second, or a wait for the GPU to finish the previews before it ([When a preview call waits](#when-a-preview-call-waits)). A present waits on the platform for a drawable, and, once it finds the layer resized, for the platform to take the layer's new size, and no longer than that second for either: a present whose configure runs out that second answers `Presented.skipped` — `preview` returns, as for any frame the layer did not take — in place of the `.surfaceChanged` refusal, every present after it answers the same at once until the platform has taken the new size, and the present after that takes a frame as any present does. The answer is the layer's own, and no word from the display stands behind it. `preview` answers nothing and refuses what it always refused.

When the view goes, end the preview, and attach a fresh layer when it comes back. Postcard Studio's one screen never goes, so the call is one of the snippets:

```swift
@MainActor
func stopPreview(_ engine: EffectsEngine) async throws {
    try await engine.endPreview()
}
```

By default the engine also lets its layer go when the app enters the background, and the next `preview` attaches it again (see [background-exports.md](background-exports.md)).

Every `CraftError.Gpu` a preview's attach or draw throws carries a reason, its `gpuRefusal`, so the app decides what to do next from it alone, never from the words and never by attaching another layer to find out:

| `gpuRefusal` | What happened | What the app does next |
|---|---|---|
| `.surfaceChanged` | The layer changed size, and the engine configured its surface again. | Draw again: the next draw goes to the new configuration, though it may be skipped, as any draw may, while the layer is covered or has no size (`previewShown` answers `.skipped`). |
| `.surfaceLost` | The surface is gone. Metal never reports a layer lost, and the engine keeps its own retain of the layer it draws into, so a layer the app lets go of is still drawn on, unseen, until the preview ends: an iOS preview does not answer this reason. | Attach a new layer. |
| `.noSurface` | The engine has a device and no layer on it: none was attached, the preview ended, its attach was refused, or another device took the place of one lost as the GPU started. | Call `preview` again: it attaches the layer whenever the engine holds none. |
| `.noDevice` | The engine renders on the CPU: it was started `.cpuOnly`, found no GPU it can use, or gave its GPU up for the background or lost it, the layer going with it. A device is the first thing an attach and a draw need, so both answer this, whether or not a layer was attached before. | Draw frames instead (`frame(params:format:)`). A GPU that is still starting has its device and answers neither, and so has one whose programs could not be compiled, while it works otherwise. Under the default `BackgroundPolicy.cpuWhenBackgrounded` the engine asks for the GPU again each time the app returns to the foreground, before any preview the app makes once it hears it is back, and attaches the layer of the last preview again; nothing asks for it again while the app stays in the foreground. |
| `.surfaceRefused` | The layer or pixel buffer cannot be previewed on: no surface can be made of the layer, or it offers no format, present mode or alpha mode the attach needs, or the device cannot draw into the buffer. | Attach another layer or buffer, or draw frames instead. |
| `.deviceError` | The device reported an error while the surface was set up or a frame was acquired, drawn or shown. | Try again: the session is kept. A device that was lost is given up before the engine's next call, and the refusals after it say so. |

Where the next step is to try again, make again the call that was refused: an attach that was refused leaves no surface attached, so attach again before drawing, and a draw that was refused draws again. `preview` does both, since it attaches the layer whenever the engine holds none.

An app that draws the frames into a texture or buffer of its own asks the engine how big to make it: `previewRequest(_:at:width:height:turn:)` takes the box in pixels, the composition (the active one when left out), the moment and the frame's turn ([When a preview call waits](#when-a-preview-call-waits)), and answers a `PreviewRequest`. Its `request` is the `frame` request that draws the composition with its own alpha, as large as fits the box and never above the composition's own pixels, which `frame(params:format:)` renders; `contentWidth` and `contentHeight` are the composition's pixel size, the size of the texture or buffer to draw it into; and `requestText` is `request` as the JSON text the engine wrote it in, which `frameJSON(params:format:)` takes, and so the same text Android answers for the same composition, moment and box. The answer sizes the buffer only: a present draws the composition as it is when the present's own turn comes, fitted into the buffer it has, so a composition whose shape changed between the two shows between bars until the next request. A box with a side below 1 throws `CraftError.InvalidParams` naming the side, and a composition that is not there throws as `frame` throws it.

### Into a pixel buffer

An app whose own compositor shows the frame, rather than Core Animation — as a binding to another language's interface does, whose texture is a pixel buffer — previews into a `CVPixelBuffer` it owns instead of a layer: `preview(_:into:at:turn:)` and `previewShown(_:into:at:turn:)` take a buffer as they take a layer. The call attaches the buffer and draws the frame into the buffer's memory on the GPU, fitted and centred as on a layer, premultiplied, between transparent bars, and answers once the GPU has written it, which is when the app hands the buffer to its compositor. `previewShown` answers `Presented.shown` once the frame is in the buffer, and `Presented.skipped` when the engine drew no frame at all. The buffer takes the engine's default preview slot from the layer, so the next preview into the layer attaches the layer again rather than draw into the buffer; a buffer shown beside the layer goes into a slot of its own (below). Unlike a layer, the buffer is attached on every call, even one the engine holds already: the free buffer a pool hands out for the next frame is never the one the engine holds.

The buffer is `kCVPixelFormatType_32BGRA` over an IOSurface. Another format and a buffer with no IOSurface are refused with `CraftError.InvalidParams` naming what each lacks, before the engine is asked. An engine with no device refuses the buffer with `CraftError.Gpu`, as it refuses a layer, and so does one whose device cannot draw into it, a side longer than the device draws or rows Metal cannot address, whose `gpuRefusal` is `.surfaceRefused`. The call writes into the buffer, so name one the compositor is not reading. A pool the app owns gives one, since it hands out only buffers nobody holds any more:

```swift
func previewBuffers(width: Int, height: Int) -> CVPixelBufferPool? {
    let attributes: [CFString: Any] = [
        kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
        kCVPixelBufferWidthKey: width,
        kCVPixelBufferHeightKey: height,
        kCVPixelBufferIOSurfacePropertiesKey: [String: Any](),
        kCVPixelBufferMetalCompatibilityKey: true,
    ]
    var pool: CVPixelBufferPool?
    CVPixelBufferPoolCreate(kCFAllocatorDefault, nil, attributes as CFDictionary, &pool)
    return pool
}
```

```swift
@MainActor
func previewFrame(
    _ engine: EffectsEngine, _ comp: ItemReference, at time: Duration, from pool: CVPixelBufferPool
) async throws -> CVPixelBuffer? {
    var buffer: CVPixelBuffer?
    CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, pool, &buffer)
    guard let buffer else { return nil }
    try await engine.preview(comp, into: buffer, at: time)
    return buffer
}
```

The engine holds the buffer it drew into until another is attached, and lets it go once the GPU has finished with it, so it goes back to the pool once the compositor lets go of it too. The engine lets the buffer go as well when it gives the GPU up for the background, as it lets a layer go, and the next preview attaches the buffer it names, so a return from the background asks nothing more of the app. A buffer's attach and presents are refused with the reasons of the table above: with no device, both answer `.noDevice`; with a device and no buffer attached, a present answers `.noSurface`, and a preview into the buffer attaches it again.

A binding to another language, which carries the request a preview draws as the `requestText` that `previewRequest(_:at:width:height:turn:)` answers, hands that text and its buffer to `previewJSON(params:into:turn:)`, or to `previewShownJSON(params:into:turn:)`, which answers `Presented` as `previewShown` does. The text reaches the engine's `present` exactly as written, so a time of 1/24 s draws the frame `frameJSON(params:format:)` renders for the same text, where the typed call's `Duration` is rounded to a whole nanosecond. The buffer is attached, and the frame drawn, in the same turn as the typed calls', and text that is not JSON is the engine's own `CraftError.InvalidParams`, as `frameJSON` throws it.

An app that holds the core `Engine` alone attaches its buffer through a `PreviewTarget` of that engine, the owner of its default preview slot, with `attach(_:turn:)`, and draws each frame into it with `present(params:)`.

### Several previews at once

An app that shows several previews of one engine at once — an editor beside a strip of thumbnails, or two cards on one screen — attaches each layer or pixel buffer into a preview slot of its own with `attachPreviewSlot(_:turn:)`, keeps the `PreviewSlot` it answers, and draws into each through its slot: `preview(_:into:at:turn:)` and `previewShown(_:into:at:turn:)` take a slot as they take a layer or a buffer, and draw into that slot's layer or buffer alone with no attach, so presents into two slots in turn need none between them:

```swift
@MainActor
func previewBesideTheEditor(
    _ engine: EffectsEngine, _ comp: ItemReference, at time: Duration, editor: CAMetalLayer, strip: CAMetalLayer
) async throws -> [PreviewSlot] {
    let slots = [try await engine.attachPreviewSlot(editor), try await engine.attachPreviewSlot(strip)]
    try await engine.preview(comp, into: slots[0], at: time)
    try await engine.preview(comp, into: slots[1], at: .zero)
    return slots
}
```

The slots sit beside the engine's default slot, which a preview into a layer or a buffer takes, and leave it alone. A layer or buffer is held by one slot at a time: one another slot holds, the default one included, is refused with `CraftError.InvalidParams` naming the slot that holds it, such as "the object is attached already, in handled slot 1".

Each slot costs a surface of its own on the GPU, a layer's two drawables at its size in pixels, so detach a slot the app no longer shows. The other slots keep drawing, and detaching a slot twice is no error:

```swift
func stopShowing(_ slot: PreviewSlot) async throws {
    try await slot.detach()
}
```

`holdsSurface(turn:)` answers whether the engine still holds a slot's layer or buffer. The engine keeps a retain of its own on it until the slot lets it go, so a layer the app lets go of is still held, and drawn on unseen, until its slot is detached. A `PreviewSlot` the app lets go of without a detach detaches itself as it is released, its detach handed to the engine at that moment, before any call made after it, so no surface outlives its slot and the same layer can be attached again at once.

The engine lets every slot go when it gives its GPU up for the background, loses its device or is shut down, and nothing attaches a slot again: the `BackgroundController` brings back the default slot's layer alone. A slot let go is empty for good: `holdsSurface` answers no, and a preview into it is refused, with `.noSurface` on an engine that has its device and with `.noDevice` while the GPU is given up, since the engine asks for a device before a surface. Once the engine is shut down, every call of a slot throws `CraftError.Internal`, "engine is closed", as every call after the end does.

So once the app hears it is back in the foreground, it attaches each layer or buffer again, into a new slot. `attachPreviewSlot(_:turn:)` takes the preview target's turn, where the controller took the place of its GPU resume the moment it heard the return, so an attach asked after that waits for the GPU the controller asks back and is made on it. One asked while the app is still away, with the GPU given up, is refused with `.noDevice`, as a preview is. Every present into a slot the effects engine attached takes the same turn, `preview` and `previewShown` into a slot and the slot's own `present` and `presentShown` alike, so one made as the app leaves waits for the GPU's suspension and is refused with `.noDevice`, never drawn on the GPU about to go. A slot keeps its engine's background policy alive: the `BackgroundController` goes on handing the GPU over for as long as any slot of the engine lives, even once the app has let go of the `EffectsEngine`, and letting go of every slot and of the engine frees them all.

The presents into every slot share the engine's one thread, in the order they were made, so a present into one slot waits behind another slot's, and behind a resized layer's configure, as the next section says.

A binding to another language draws into a slot with the slot's own `present(params:turn:)` or `presentShown(params:turn:)`, handing it the `requestText` that `previewRequest(_:at:width:height:turn:)` answers. An app that holds the core `Engine` attaches into a slot of its own with `attachMetalLayerSlot(_:turn:)` and `attachPixelBufferSlot(_:turn:)`.

### What the engine keeps in memory

A frame shown again takes its processed layers and its footage frames from memory, where the engine keeps them within one budget, and the least useful go first once it is full. The budget follows the memory the app may have, which on an iPhone is the limit iOS sets the app: 1 GB of it is kept back for the app itself, four fifths of the rest is the budget, half of that where the phone was short of memory as the engine started, and never less than 192 MiB. An app changes what is kept back with `exec` of `prefs.set` and the key `memory.ramReservedGb`, in whole gigabytes, and its value wins: no project carries a setting, and what another engine of the app keeps back changes nothing for this one. It stands until the engine is shut down, since the engine saves no settings, or until `prefs.reset` of every setting or of the `memory` page, which gives back the phone's own figure above. The value 6, EffectCraft's own default, stands for the phone's own figure: `prefs.get` answers that figure once it is set, but a step of the same `engine.batch` still reads 6. An app that wants the kept layers at their least sets more.

Two engines in one app share one budget, the budget of the one called last. The kept layers do not stand in an export's way: where they leave too little memory for its frame, as many as it lacks are let go before it begins, all but those another render is using at that moment, and it is refused only where that is not enough. iOS counts the memory let go of as the app's for up to about four seconds more, and an export that needs it begins once iOS has it back, so its first frame may come that much later. Where six seconds do not bring back enough, the rest of the layers are let go of too, and the export is refused where that is not enough either. So an export whose frame never fits is refused after about six seconds where layers were let go of for it, after about twelve where they were both times, and at once where none could be. Right after another export each may take up to six seconds more.

While an export runs, the kept layers take no more memory than there is past all that the export may take, whatever the budget, so that they do not take what its frames count on. An export renders no more frames at once than the memory there is for it and them holds past a third of it, or past their whole budget where that is less, but one at the least: the layers of a picture that stands still then find a place, and are rendered once and not again on each frame. It renders more only where the caches still keep every layer of its frames in flight and there is room for one frame more beside them, or where the GPU makes the room by drawing one frame at a time and not several and all that stands still keeps its place, and fewer only where that keeps finished layers that would lose their place.

Two engines' exports may run at the same time where there is memory for all that both may take on their threads. Where there is not, the one started later waits for the other to end, as a second 4K export does on most phones.

An export also runs beside the preview of another engine, and the memory decides how each is made. A preview is never refused for an export. Each of its frames is counted before the GPU draws it, and where the memory does not hold what it takes there, as with three blurred 4K layers beside a 4K export on an iPhone with 6 GB, the CPU makes the layers that stand still and the GPU puts them together, or the CPU draws the whole frame. Such a preview shows fewer frames a second until the export has ended. An export begun while the preview plays needs the memory its frames leave. Where that does not hold a frame of the export, as with three blurred 4K layers there begun before it, or one whose blur changes with every frame, it waits up to four seconds for the preview to end, or up to eight where a frame of it is still being drawn by then and it cannot yet tell what such frames take, not counting the platform's slowest answer about the memory, with progress 0 of 0, and is then refused before anything is written, in words that name the preview. Those are times of waiting: an app that sets a limit of its own by them can stop an export just before it is let in. So an app stops a heavy preview as it asks for an export in another engine. While another engine has the GPU an export also leaves it room for a frame, and may take a little longer for that.

Once an export has ended, iOS counts its memory as the app's for some seconds more, and so it does the kept layers let go of for one, also where that one was stopped or refused. An export that needs that memory begins as iOS has it back, and none is refused for want of memory within six seconds of either. An export that waits can be stopped as at any other time.

### When a preview call waits

The engine runs one call at a time, in the order the calls were made, so a preview call — `preview(_:into:at:turn:)`, `previewShown(_:into:at:turn:)`, their JSON forms `previewJSON(params:into:turn:)` and `previewShownJSON(params:into:turn:)`, and `endPreview(turn:)`, a `PreviewTarget`'s `attach(_:turn:)`, of a layer or of a pixel buffer, and `detach(turn:)` under them, a preview into a slot and `attachPreviewSlot(_:turn:)`, a `PreviewSlot`'s `present`, `presentShown`, `detach` and `holdsSurface`, and the engine handle's `attachMetalLayer(_:turn:)`, `attachPixelBuffer(_:turn:)`, `attachMetalLayerSlot(_:turn:)`, `attachPixelBufferSlot(_:turn:)`, `present`, `presentShown`, `detachPreview` and `hasPreviewSurface` — waits, and so does the request that prepares a frame, `previewRequest(_:at:width:height:turn:)` or its JSON form `requestJSONWithTurn(_:params:turn:)`:

- behind the call the engine is running when it is made, until that call ends;
- behind every call made before it that the engine has not run yet;
- for a long job — `export`, `template.render` or `contentFill.generate`, each a method that reports progress — for the job's whole length, whether the job was running when the call was made or was made before it, though while the job still waits for a GPU that is starting, an attach, a detach or `hasPreviewSurface` with no preview ahead of it is answered at once;
- behind what was asked before it through the same `EffectsEngine` or `PreviewTarget`: `preview` and `previewShown` into a layer or a buffer, and their JSON forms, each attach and present as one step, which another of them enters only once it has ended, and a `PreviewTarget`'s attaches and endings, and the `BackgroundController`'s suspension and resume of the GPU, which it asks of the target, take turns with one another, so that the layer the target remembers is the one the engine was handed last. A slot's attach and its presents, a preview into a slot among them, are steps of the `PreviewTarget`'s turn too, though of none of the previews' own. The suspension alone waits for none of the steps ahead of it, since the app is leaving, and an attach or a present it passes whose turn had not come is refused with `.noDevice`; a slot's `detach` and `holdsSurface`, which send the GPU no work, take no turn.

Each takes a `turn` (the handle's own calls in their `WithTurn` forms). `.inOrder`, what a call that names none takes, waits in every one of those cases. `.unlessBusy` waits in the same ones but the job's, where the call is refused with `CraftError.Busy` instead: the documentation of `PreviewTurn.unlessBusy` says when, and what a call refused so leaves as it was. The app keeps showing its last frame and asks again. Nor does a preview call on `.unlessBusy` wait out a job for a call ahead of it through the same `EffectsEngine` or `PreviewTarget`: while that call has not ended, it asks the engine every tenth of a second whether a job holds it up, so it is refused within two tenths of a second and the job's report. A preview into a layer or a buffer, `preview` or `previewShown` or a JSON form of either, is an attach then a draw, so a `CraftError.Busy` on its draw leaves its attach in place, and asking again with the same layer or buffer completes the draw.

Once its turn has come, a preview waits before it renders until the GPU has no more than one of the engine's previews before it left to finish, into whichever layer or buffer, so that previews asked for as fast as they are answered hold the memory of two frames at most. Where a second frame as large as the last would leave the app less than 1.5 GiB of what it may still have, the preview waits for that one too, and they hold the memory of one: an iPhone 12 Pro has room for two frames of 1080p, and for two of 4K only where they are light. It waits for no other engine's work: each has a GPU device of its own. Where the GPU has not finished within five seconds, the preview renders nothing: into a layer it is a frame the layer did not take, which `previewShown` answers `Presented.skipped`, and into a buffer, which a call that returns has written, it throws `CraftError.Gpu`. Asking again waits again.

A frame made of several calls takes one `turn` in all of them. An app that sizes its buffer by `previewRequest` asks that first, so during a long job it is the call that meets the job: on `.unlessBusy` it is refused there, before a buffer is made or attached, and in order it waits out the job there, and the frame is drawn once the job has ended. A request asked in order ahead of a preview that does not wait still waits out the whole job, so the refusal the preview would have given never reaches the app. `frame`, which renders a frame for the app to draw itself, takes no `turn` and waits in order, and so does `frameJSON`.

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

A cancel that reaches the job while the export runs ends it cancelled, so that `result` throws `CraftError.Cancelled`, even where the export had finished as the cancel came: the engine looks for the cancel once more as the export ends, and deletes the file, unless it has taken an earlier one's place. Only a failure of the engine's own stands, and `result` throws it. A cancel that comes in the instant after, with the engine's answer on its way to the job, ends it cancelled too, and the job deletes the finished file likewise before `result` throws. A cancel that comes once the job has its answer changes nothing, and the file is then the app's.

The engine writes only inside the folder `Folders.container` names, which `Folders.appDefault` makes the app's own sandbox. So an export's output is a temporary path of the app's in there, under `tmp` say: one in an app group's shared folder, which lies outside the sandbox, is refused with `CraftError.Io`. Render there, and once `result` has answered, do something with the file, usually move it to the photo library. Two engines may export into one folder at once, each to files of its own ([background-exports.md](background-exports.md#two-engines-one-folder)). A stopped or failed export leaves no file of the item it stopped: the engine deletes what it had written before `result` throws `CraftError.Cancelled`, or the export's own error, unchanged. An export also fails, unless its request says `allowMissing`, with `CraftError.CommandFailed` in the engine's words, which name the file, where footage it shows gives no picture part way: a movie that cannot be decoded, or a vector that cannot be drawn. Asking for the hardware encoder changes none of that, but for a picture that only an expression reads (`sampleImage`): a movie that encoder makes fails there too, where EffectCraft's encoders take the picture as transparent and render on. A file the disk would not let go of is named after that error's message, or by a `CraftError.Io` in place of `Cancelled`, and the engine's next `start` deletes it. One the system kills leaves a hidden folder beside the output, which the engine's next `start` removes ([background-exports.md](background-exports.md)). So a file at the output means a finished render. An export renders apart and moves each file to its output once it is whole, whichever encoder makes it and with `allowMissing` too, so a file that was already there is as it was until the new one takes its place, and an export that fails or is stopped before then, a full disk among the reasons, never touches it. An output the export still has to write that cannot be replaced, a folder, a file the app may not write or one in a folder it may not write in, fails the export before that output renders: before anything does, but for a later segment or output module, whose turn comes once those before it are at their outputs. With Skip Existing Files (`skipExisting`) a frame that is there is kept and asks nothing of the folder it stands in, so a sequence whose every frame is there finishes in a folder the app may not write in; one that has gone by the time the others are drawn, or is no file any more, fails the item, since the sequence would lack it. The frames of a sequence move one after another, so an export over earlier ones that fails as they move can leave new frames beside earlier ones ([background-exports.md](background-exports.md) says how to tell). An export over an earlier file needs room on the disk for both. A queue that fails at one item still renders the others, and a queue that is stopped has finished the items before the one it stopped: either keeps the files of those that finished, and `renderQueue.list` gives each item's `status` and, for a `Done` one, its `last_output`. A single export that is stopped, and any export that panics, keeps no file but one that has taken an earlier file's place. So once `result` has thrown `CraftError.Cancelled`, the output path holds nothing or a whole file: where a file stood there before the job, that file as it was, or the finished new one where the cancel came once it had taken its place; where another export has finished at the path meanwhile, that export's; and where anything else has put a file there, that one, unless it came in one of the two short moments that [background-exports.md](background-exports.md) names. So an app that wants the earlier movie after any cancel renders to a path where nothing stands, and moves the finished file over the earlier movie itself once `result` has answered. A finished content fill is not taken back: a cancel that comes in the instant after `contentFill.generate` has finished leaves the layer it added, with its frames.

An export that lacks something it needs goes on only where the request says it may, through `extra`. Where nothing provides an effect the export would run, as in a project made with a plug-in the app has not loaded, `result` throws `CraftError.CommandFailed`, which names the effects, and nothing is written; `"allowMissingEffects": true` renders without them. An effect that is off, or on a layer the export does not draw, refuses nothing. Where footage is missing the export is refused in the same way, naming the file, and it fails part way where a movie or a vector gives no picture; `"allowMissing": true` renders both, without those pictures. `templates.render` takes the same two, and the `warnings` of its answer then name each layer of the template that lost an effect, beside those whose font the phone lacks. An export refused before its render starts leaves the project and its undo history as they were, and a template's leaves no instance behind, so the same call made again with the field makes one. A request for the project's own queue keeps what the engine wrote on the items it refused, since that is where an app that shows its queue reads why an item did not render.

## Commands without a wrapper

EffectCraft's desktop runs scripts; the phone build never does — the confined engine refuses every command that runs one. What an app does instead is run the engine's calls in succession: `exec` sends one command by its id, and `run` sends a list:

```swift
func addTitle(_ engine: EffectsEngine, to comp: ItemReference, title: String) async throws -> JSONValue {
    try await engine.exec("layer.newText", params: ["comp": comp.jsonValue, "text": .string(title)])
}
```

```swift
func titleAndCaption(in comp: ItemReference, title: String, caption: String) -> [RunStep] {
    [
        EffectsEngine.LayerCommands.newTextStep(text: .string(title), extra: ["comp": comp.jsonValue]),
        EffectsEngine.LayerCommands.newTextStep(text: .string(caption), extra: ["comp": comp.jsonValue]),
    ]
}

/// Several commands in succession, in order: a step that fails stops the run there, and the steps
/// before it keep what they did.
func addTitleAndCaption(
    _ engine: EffectsEngine,
    to comp: ItemReference,
    title: String,
    caption: String
) async throws -> JSONValue {
    try await engine.run(titleAndCaption(in: comp, title: title, caption: caption))
}

/// The same steps as one undo step, through the engine's batch command.
func addTitleAndCaptionAsOneUndoStep(
    _ engine: EffectsEngine,
    to comp: ItemReference,
    title: String,
    caption: String
) async throws -> JSONValue {
    try await engine.engine.batchSteps(
        titleAndCaption(in: comp, title: title, caption: caption),
        label: "Title and caption"
    )
}
```

Each command has a typed step beside its typed call, `EffectsEngine.LayerCommands.newTextStep(...)` for `layer.newText`, which takes the call's own parameters and sends the keys the call sends. `run`, and `batchSteps` of the `engine` namespace, the engine's batch command, take a list of them, which may mix in a `RunStep("command", params:)` for a command no typed step covers. `run` reads every step before it runs the first, so a malformed step anywhere runs none of them; it then runs the steps in order and stops at the first that fails, throwing `CraftError.CommandFailed` naming that step, while the steps before it keep what they did. The batch runs its steps as one undo step. Before it runs, the confined engine checks every step, and refuses the whole batch, running nothing, for a step that writes or reads again the project's own file, or queues a render to an output the engine would derive from where that file sits, as a save that names no path, `file.incrementAndSave`, `file.revert` and a `renderQueue.add` that names no output do (`Confinement::check_command` in EffectCraft's `crates/automation/src/confine.rs` at the pin): such a step runs on its own. A step whose documentation puts it in `run` alone, as `batchStep`'s does, is refused only when the batch reaches it, since the engine runs no batch inside a batch (`NOT_IN_BATCH` in `crates/engine/src/cmd/batch.rs`). What a batch that fails puts back, and what it leaves, is in "Opening a project" below. Values in and out are `JSONValue`, whose cases mirror JSON. An object is a dictionary keyed by `JSONKey`, which a string literal writes, `fields["name"]`, and `JSONKey(name)` makes of a `String`; two keys are one only when their Unicode scalars are the same, as in the engine, so an accented letter spelt as one scalar and the same letter spelt with a combining accent are two keys. `JSONValue(jsonText:)` and `jsonText()` read and write JSON text with every key kept, which `JSONDecoder` and `JSONEncoder`, naming a member by a `String`, cannot. The [command reference](generated/commands.md) lists every command with its keys, types and requiredness.

Where a call takes an `ItemReference` for an item, it takes one of four forms: `.number(_:)`, an id, written as a number; `.place(_:)`, a place counted from 1, written `"#"` and the place; `.name(_:)`, a name, written as its text; and `.id(_:)`, an id alone, written `"@"` and the id. An integer literal is a number and a string literal a name. Where a key takes a `JSONValue`, as a `layer` or `comp` key of a generated call does where the codegen did not find the command reading it as a reference (the [command reference](generated/commands.md) gives each key's type), a form's `jsonValue` is what it takes. Not every kind of item reads every form: each form's documentation says which read it, and the facade model's `referenceForms` (`rust/effects/craftbridge-effects-codegen/generated/facade-model.json`) says in full how a composition, a layer, a tracker, an effect and a mask read each one, and what each falls back to when no item answers.

## The generic door, for a binding to another language

The typed calls are what an app uses: `exec`, `run`, `export`, `frame` and the rest name what each request takes, and the compiler checks what the app hands them. Under them sits a generic door of three calls on `EffectsEngine`, and a buffer preview beside them, which a Swift app has no need of. It is for a binding to another language — a Flutter plugin, for one — which carries every engine call as a method's name with its parameters as JSON text, so that a method the engine gains reaches the other language with no new Swift. Each call has a form in JSON text, which a binding uses, and a form in `JSONValue`, which the typed calls are built on:

- `requestJSON(_:params:)`, and `request(_:_:)` beside it, send one request by its method and answer its reply; `requestJSONWithTurn(_:params:turn:)` sends it on the `turn` the frame it prepares is shown on ([When a preview call waits](#when-a-preview-call-waits)), and has no `JSONValue` form, since the typed `previewRequest(_:at:width:height:turn:)` is built on it;
- `jobJSON(_:params:progress:)`, and `job(_:_:progress:)`, start a method that reports progress, as `export` does, and answer its `ExportJob` at once;
- `frameJSON(params:format:)`, and `frame(params:format:)`, render one frame from the `frame` request's own keys and answer its bytes;
- `previewJSON(params:into:turn:)` and `previewShownJSON(params:into:turn:)` draw the frame of a `present` request, that request's own keys as JSON text, into a `CVPixelBuffer` ([Into a pixel buffer](#into-a-pixel-buffer)), taking the `turn` the typed calls take ([When a preview call waits](#when-a-preview-call-waits)). They have no `JSONValue` form: the typed `preview(_:into:at:turn:)` and `previewShown(_:into:at:turn:)` are built on them.

The methods `requestJSON` and `request` answer are `commands`, `exec`, `get`, `info`, `new`, `open`, `previewRequest`, `props`, `replay`, `run`, `save`, `saveAs`, `set`, `template.open`, `template.setMedia` and `timings`. The [command reference](generated/commands.md#engine-requests) lists the keys of each, and those of the requests the other calls answer. A command is none of these: a binding sends it through `exec`, by its id, as `{"command": "text.fonts"}`.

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

An opening checks the project's media before it answers. A project names each of its media, every video, image, audio file and sequence, by its whole path, and the folder an app's files sit in moves: the container's path changes when the app is updated. So a call that leaves open a project it opened, by `file.open`, `file.openRecent` or `file.revert`, or began, by `file.newProject` and the other commands that start one, runs EffectCraft's own footage check to its end before it answers: the typed `open`, `exec`, `run`, an `engine.batch`, `replay` and the MCP tools alike. It does so whatever the call answers: a `run` that throws at a later step, a batch that keeps its steps, a tool's rows, or a `replay` with a line that failed, was refused or was expected to fail, leaves that project open, and checked. What the check finds, and where it looks again for media a moved project lost, sequences included, is EffectCraft's rule, not the plugin's (EffectCraft's `crates/engine/src/footage/footage_check.rs` and `crates/engine/src/cmd/relink_moved.rs` at the pin): what it cannot find is reported missing, in the `missing` flag of each item `project.summary` answers and in the list `footage.missing` answers (`summary` in EffectCraft's `crates/engine/src/cmd/query.rs` and `missing` in its `crates/engine/src/cmd/relink_moved.rs` at the pin), and the app relinks it. The flag says what that check found. For an image sequence that means two limits: a sequence counts as found while any one of its frames exists, its missing frames rendering as placeholders, so the flag does not detect a sequence that lost only some of its frames; and once the project has moved, a sequence is looked for again only through its first frame's stored path, so one whose first frame is gone is reported missing even when other frames sit under the new folder (`available` in EffectCraft's `crates/engine/src/footage/footage_check.rs` and `find_moved` in its `crates/engine/src/cmd/relink_moved.rs` at the pin). `project.summary` and `footage.missing`, read after the call, answer what the check found; what the call itself answers is from before the check: the `open_project` tool's reply, and a read the call makes itself, such as a `project.summary` inside a `run` or an `engine.batch`. The check makes no undo step and keeps a saved project clean, and the call answers its own command's answer. The check runs inline, so its findings are written before the call answers and every read after the call sees them.

The check looks under the project's own folder alone, so before it runs the opening follows the app's other files itself. An update gives the app's container and its bundle new paths, and each start of an engine records both, in `former-roots.json` in the config folder. An opening names each file of the project's media that lay below a path either has had, and is not where the project names it, at the same place below the path that root has now, when a file is there. So a saved project may name, and still finds after an update:

- a file anywhere in the app's container: under the project's own folder, elsewhere, or among the staged copies, which hold the media of a template, a Lottie file or a vector file imported from the bundle;
- a file read straight from the bundle, while the updated bundle keeps its folder's name and holds a file at the same place.

An app and an extension that share one config folder each follow their own bundle, told by its folder's name (`Card.app`, `Share.appex`), and the container they share. Two apps that share a config folder give their bundles different names, since a name is all that tells one's former bundle from the other's. If both have one name, a start that finds the two bundles marks the name in the record, and neither is followed while the mark is there. A start that finds only its own takes the other's former bundle for its own.

Every other path is left as the project names it: one outside both roots, such as another app's or another volume's, and one with no file at its new place. The check then looks for it beside the project, by EffectCraft's rule above: it tries the last one to four parts of the path, the file's name among them, under the project's own folder. So it can find another file of the same name there, and it does not find one that lies deeper. What neither finds is reported missing, and the app relinks it.

Following a root makes no undo step and no unsaved change, as the check makes none, so the project's file keeps the old paths until the app saves it. It runs only before the check: a step that follows the opening in the same call still finds the media where the file names them, and a call that answers unchecked leaves them there, so the app opens the file again in a call of its own. A call that checks writes what it found into every state its own edits left in the undo history too, so an undo, a redo or a jump in the history after it leaves each medium where the opening found it, and each missing one told as missing.

The record reaches only so far, and past it an opening has the check alone, as every other path has: it tries the last one to four parts of the path, and the app relinks what it does not find:

- It begins at the first start of an SDK that keeps it, so a move before that start is not in it.
- It holds the newest 512 places, which are 256 updates that each move both roots. A project last saved before the oldest of them, and not since, names places it no longer holds. The mark of a bundle folder's name that two folders had is one of the 512 too: once it is gone, the name begins a new history with none of the folders it had before.
- A record that cannot be read, because it is damaged, too long or no plain file, is left as it is: the engine starts and follows no root. One that cannot be written, on a full disk or while another engine keeps it locked, is left as it is too: the engine starts and follows the roots it holds. Either way the start does not record where the roots stand, and each later start tries again. A damaged record stays until the app removes the file.

A project the call saved to another file after it opened it (`file.saveAs`, `file.incrementAndSave`, and `file.save` given a `path`) is checked too, and the check looks beside the file the project then stands at. One the call began names media of its own when it began on the project the settings name as the template of new ones, or when a saved project was imported into it, and those are followed and checked where they are named; it has no folder to look in beside itself until it is saved. A call answers unchecked when it opened and began no project, or only in an atomic `engine.batch` that failed, which puts the project it replaced back; and when such a batch left the session at a file other than the open project's, or at none, and the call did not save the project after it (below). The app then runs the check itself and waits for it, as an opening does, once the session stands at the open project's own file (below): `try await engine.footage.check(wait: true)`.

An `engine.batch` that fails, `batchSteps` among them, puts back the project, its history, its editor state and, unless a step set it anew, what the project was last saved as, when it is atomic, as it is by default, and nothing else (`batch` in EffectCraft's `crates/engine/src/cmd/batch.rs` at the pin); one that is not atomic keeps the steps before the one that failed. A save sets anew what the project was last saved as, and so do an opening, a new project and, where the project has no unsaved edits, a footage check or a reload of changed footage that finds its media changed (`Session::mark_saved` in `crates/engine/src/session/edit.rs`). The project put back is then held against what that step left, so it can read as one with unsaved edits (`dirty` in `project.summary`) though its own file holds it as it is. What a step did outside those stays done until EffectCraft takes it back too. A file a step wrote stays written: a save to a path inside the batch keeps on disk what the batch had made before it saved, which the session no longer holds. And the session can stand at a file other than the open project's: the batch does not put back the file the session stands at, which an opening inside it moved (`Session::path` in `crates/engine/src/lib.rs`, which the opening sets through `Session::replace_project` in `crates/engine/src/session/edit.rs`). A footage check looks for the media under the folder of that file, and a save that names no path writes the open project over it, so an app saves the project to its own file, by its path, before it runs one. That save writes the project as the batch restored it, with any edits it held that were not yet saved, to that file; whether to save is the app's choice.

## Background tasks

A command started in the background, such as `file.import` with `background: true`, lands by itself, as it does in EffectCraft's desktop app: the engine applies the finished task to the document on its own thread, with no call from the app, within one progress beat (100 ms) of its finishing, or as soon as the call the engine is answering then has ended, since nothing lands during a call. `jobs.list` then lists it under `finished`, as it lists a task it applied itself, so an app reads `jobs.list` to show a task's progress, never to make it land. EffectCraft's render queue and its analyses (`track.*`, `roto.*`) are no such tasks: their own commands answer how they stand.

`EffectsEngine.listenForTasks(_:)` hands its handler each event of the app's background work from then on, a `TaskEvent`. `.landed(record:)` is a task that landed, told once, with its record as JSON text: the record `jobs.list` lists under `finished`, with its `id`, `kind`, `label`, `status` (`done`, `cancelled` or `failed`), `message`, `result` and `seconds`. It hears every task that lands, whatever applied it: the engine's own beat, a call such as `jobs.list` or `jobs.wait`, or a command that waited for its task. EffectCraft keeps the records of its newest 50 tasks alone, and the engine reads them after each call and at each beat; when 50 or more land between two of those reads, in one call that waits for that many tasks or within one beat, the oldest may have gone before they were read, and the engine cannot tell whether any did. The handler is then told `.missed`, once, before the records that were kept, so it knows its count of tasks may be short; what a missed task did is in the document, not in any record. The handler runs on the engine's thread, between two calls, so it returns quickly. Tasks land whether a handler is set or not, and one that landed before the handler was set is not handed to it. The call waits its turn as every call does, so one made during an export takes hold once the export has ended, and once `listenForTasks(nil)` has returned, the handler it replaced hears nothing more; nothing is heard once the engine has shut down.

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

Everything the engine can refuse you with is a `CraftError`: bad parameters (`InvalidParams`), a command that failed (`CommandFailed`, naming the step of a `run`), a missing item (`NotFound`), something this phone or build cannot do (`Unsupported`), a stopped export (`Cancelled`), disk trouble (`Io`), GPU trouble (`Gpu`), a preview call or a request that would not wait for a long job (`Busy`, above), and `Internal` for anything else — never a crash. Each carries the engine's own words as its `errorDescription`. The sample tells a stopped export from a failed one:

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

## Testing on the host

A binding's tests, or an app's, can hold their code to what the SDK answers with no simulator. The conformance runner's `--answers`, which `tools/answers.sh` builds and a CraftBridge release carries beside its libraries, makes each engine call through the native call `requestJSON` makes and answers it on a line: the reply `requestJSON` returns, or a refusal as the `CraftError` case it throws and that error's `errorDescription`. [conformance/effects/README.md](../conformance/effects/README.md#answering-a-call-as-the-sdks-do) says what each line it reads and writes holds.

## When the app leaves the foreground

An export longer than a few seconds needs the platform's background machinery. For iOS — continued processing tasks on iOS 26, the engine's own background task on 17–25, and recovery from a kill — read [background-exports.md](background-exports.md). By default the engine uses its GPU no more once the app is in the background, and an export under way goes on on the CPU: that guide says what it costs, and how an app keeps the GPU.

## Credits the app carries

The XCFramework carries no notice of its own. Whenever `rust/Cargo.lock` lists `jpeg-encoder`, the native library holds code derived from the Independent JPEG Group's software, and an app that ships it carries that Group's credit in its own documentation, and, where it ships any of that code's source too, the IJG licence with it and a note of every change made to the original files: [NOTICE](../NOTICE) gives the wording and what else that licence asks.

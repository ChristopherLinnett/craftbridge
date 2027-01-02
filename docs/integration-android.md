# Integrating CraftBridge into an Android app

CraftBridge is an Android SDK that puts EffectCraft's rendering engine, made by the ArtCraft team, inside an app. One engine holds one document and takes the commands the desktop app's engine takes, bar those the phone's confined engine refuses, every command that runs a script among them; the SDK wraps them in Kotlin calls that suspend and throw `CraftException`. Every Kotlin block in this guide is a run of lines of a file the Postcard Studio sample under `android/samples/postcard-studio` compiles: the app's own code wherever the app makes the call, and `GuideSnippets.kt`, in the sample's debug source set alone, for the few calls the app never makes. The gate builds the sample against the SDK and refuses a guide block that is no such run, so what you read here builds. A name in a block that the SDK does not have is the sample's own: take the file that defines it with the block, or write your own.

The sample runs the whole loop for a birthday card: open a template, fill its two controls, preview the card, export an MP4. This guide follows the same order. For exports that must survive the app leaving the foreground, see [background-exports.md](background-exports.md); for every command and key, see the [generated command reference](generated/commands.md).

## What you need

- `minSdk` 29 (Android 10) or later; compile against SDK 37.
- Kotlin with coroutine support: the engine's calls are `suspend` functions, called from your coroutine scope. The SDK brings `kotlinx-coroutines-core` alone. A scope on the main thread, such as `MainScope()`, also needs `org.jetbrains.kotlinx:kotlinx-coroutines-android` among the app's dependencies, which AndroidX's lifecycle libraries bring with them; without it the app ends with `Module with the Main dispatcher is missing`.
- A Kotlin compiler of 2.3 or later, since an older one cannot read the SDK's classes. The SDK is built and tested with the Android Gradle plugin 9.5.1, Kotlin 2.4.21, Gradle 9.9.1 and JDK 21. From version 9 on that plugin compiles an app's Kotlin itself, and refuses `org.jetbrains.kotlin.android` applied to a module, so the app's module applies `com.android.application` alone. The compiler it brings may be older than the SDK needs: the root build then names a newer one, with `apply false`, as the README's lines do.
- More memory for Gradle than its default of 512 MiB, once a build packages two variants together, as `assemble` does: the native library holds two ABIs, and on the default such a build ends with `Cannot reserve … bytes of direct buffer memory`. `org.gradle.jvmargs=-Xmx2048m` in the app's `gradle.properties` is enough for two.
- The SDK, from one of two places. From a release, the README's [In an Android app](../README.md#in-an-android-app) has the lines, and nothing else in this guide differs. From source, for a commit between two releases, an app takes this repository's Gradle build, `android/sdk`, as the sample does: as an included build that answers the SDK's Maven coordinates with its own modules `:core` and `:effects`, once `tools/build-android.sh` has built the native library into the module that packages it, which git never holds. The README's [From source](../README.md#from-source) has the commands. Then:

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

`OpenedOnce` and `Opened` are the sample's own, in its `OpenedOnce.kt`, and so is `birthdayCardTemplate`, in `CardTemplate.kt`: an app takes those files along, or keeps its one engine in a way of its own.

The default `Folders.appDefault(context)` is the layout the SDK recommends: settings in the app's files, installed models and staged copies of imported media in the files Android keeps but never backs up, and what can be thrown away in the app's cache, which the system may empty. The start asks for the GPU unless `gpu` says otherwise, and throws `CraftException` rather than crashing on anything wrong with the folders.

The GPU starts beside the engine: its programs are compiled at every start, from 2 s of work on a cool Xiaomi 17 Pro Max to 3 s on a warm one. The engine answers calls meanwhile: `frameBitmap` and `preview` draw on the CPU, whose picture is the GPU's to within EffectCraft's own tolerance, and the engine moves to the GPU between two calls once it is ready, so an app starts the engine and shows its first preview without waiting for anything. An export waits for the GPU before its first frame, reporting no progress until then, and can be cancelled while it waits. What is asked behind it waits for it, as behind an export that runs ([When a preview call waits](#when-a-preview-call-waits)), but `suspendGpu` is answered at once all the same: the export then renders on the CPU, and a `present` that was still waiting behind it answers `GpuException` with `NO_DEVICE`. `info`, asked with `core.request("info")`, says under `gpu` where the engine draws: `the GPU is starting; renders run on the CPU until it is ready`, then the adapter's name, or why the engine stays on the CPU. An app that reads it to tell whether the phone has a GPU asks again while it says that the GPU is starting. A GPU that fails to start leaves the engine on the CPU until a `resumeGpu` has it try again. The previews go on all the same, drawn on the CPU. Where the driver refuses one of the programs, though, Android's GPU device is lost, with every surface on it. The engine then has another to show on once a preview asks for it: the next `EffectsEngine.preview` attaches its surface again by itself, and an app that attaches surfaces of its own attaches each again where `holdsPreview` answers no, or where a present is refused with `NO_SURFACE`. If that device is lost too, previews are refused with `NO_DEVICE`. On an emulator whose GPU is software the engine never says so: nothing can be drawn there while the programs are compiled, so they are compiled before it answers its first call.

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

The card names its instance by the identity the engine gave it, and asks nothing before a `set`. An open answers the instance in the project the engine opened it in: the engine runs calls in the order it receives them, so an open that runs after a call that replaced the project opens in the replacement, and its card names the instance made there. Once the instance has gone — its project replaced, or an undo, a history jump or a delete removed it — every `set` throws `NotFoundException`, in the engine's words, and changes nothing. A template with no control an instance can set opens with no identity, and a `set` on it throws `NotFoundException`, as a control the card lacks does.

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

Every `GpuException` a preview's attach or draw answers carries a `reason`, a `GpuRefusal`, so the app decides what to do next from it alone, never from the words and never by attaching another surface to find out:

| `reason` | What happened | What the app does next |
|---|---|---|
| `SURFACE_CHANGED` | The surface changed size or format, and the engine configured it again. | Draw again: the next draw goes to the new configuration, though it may be skipped, as any draw may, while the surface is covered or has no size (`presentShown` answers `Presented.SKIPPED`). |
| `SURFACE_LOST` | The surface is gone: the app released it, or its consumer went away. Every draw answers this until another surface is attached. | Attach a new surface. |
| `NO_SURFACE` | The engine has a device and no surface in the slot the call acts on: none was attached, it was detached or its handle closed, its attach was refused, `resumeGpu` brought the GPU back, or another device took the place of one lost as the GPU started; neither brings a surface back with it. | Attach the surface. |
| `NO_DEVICE` | The engine renders on the CPU: it was started `CPU_ONLY`, found no GPU it can use, or gave its GPU up (`suspendGpu`) or lost it, the surface going with it; a GPU that is still starting has its device and answers neither, and so has one that lacks what the programs need, while it works otherwise. A device is the first thing an attach and a draw need, so both answer this, whether or not a surface was attached before. | Draw frames instead (`frameBitmap`, `frameHardwareBuffer`), or attach the surface again once `resumeGpu` answers no CPU note. |
| `SURFACE_REFUSED` | The surface cannot be previewed on: no surface can be made of it, as of one whose consumer is already gone, or it offers no format, present mode or alpha mode the attach asked for. | Attach another surface, or this one without `PreviewAlpha.PREMULTIPLIED`, or draw frames instead. |
| `DEVICE_ERROR` | The device reported an error while the surface was set up or a frame was acquired, drawn or shown. | Try again: the session is kept. A device that was lost is given up before the engine's next call, and the refusals after it say so. |

Where the next step is to try again, make again the call that was refused: an attach that was refused leaves no surface attached, so attach again before drawing, and a draw that was refused draws again.

The preview shows the composition over black: bars drawn around a letterboxed frame, and a translucent layer of the composition, all reach the surface as opaque pixels. That is what a `SurfaceView` wants and what every attach that names no alpha writes. A surface whose window composites alpha itself — a `TextureView`'s, a Flutter `Texture`'s — can be asked at the attach to carry the composition's alpha instead: the core engine's `attachPreview(surface, alpha)` with `PreviewAlpha.PREMULTIPLIED` writes the frame's own alpha, premultiplied, which is the one reading those compositors take, and clears the letterbox bars transparent, so the composition shows over whatever the app draws behind it. That request is never answered with another picture: a surface that offers no alpha mode to carry premultiplied alpha refuses the attach with `GpuException`, naming the modes it looked for, and the app attaches it the default way instead. The choice belongs to the attach and is kept with the surface until it is detached or attached again: `holdsPreview(surface, alpha)` reports an attached surface under the alpha its attach asked for, and `holdsPreview(surface)` — what a call that previews the default way asks — answers no for a surface attached with the other alpha. So `preview(surface, …)` attaches such a surface afresh, over black: an app that attached its surface to carry alpha draws into it with the `preview` that names no surface. iOS needs no such request: its preview carries the composition's alpha already.

An app that draws the frames into a texture or buffer of its own asks the engine how big to make it: `previewRequest(width = …, height = …, comp = …, time = …, turn = …)` takes the box in pixels, the composition (the active one when left out), the moment and the frame's turn (below), and answers a `PreviewRequest`. Its `request` is the `frame` request that draws the composition with its own alpha, as large as fits the box and never above the composition's own pixels, which the core's `frame` renders; `contentWidth` and `contentHeight` are the composition's pixel size, the size of the texture or buffer to draw it into; and `requestText` is `request` as the JSON text the engine wrote it in, which the core's `frame`, `frameBitmap`, `frameHardwareBuffer` and `present` take, and so the same text iOS answers for the same composition, moment and box. The answer sizes the surface only: a present draws the composition as it is when the present's own turn comes, fitted into the surface it has, so a composition whose shape changed between the two shows between bars until the next request. A box with a side below 1 throws `InvalidParamsException` naming the side, and a composition that is not there throws as `frame` throws it. The core's `presentShown` takes that text too, draws the frame `present` draws, and answers what the surface did with it (`Engine::present_shown`): `Presented.SHOWN` when the surface took the frame and queued it for display, and `Presented.SKIPPED` when it took none, being a surface with no size or one covered, a wait on the platform that gave up after the engine's second, a wait for the GPU to finish the previews before it ([When a preview call waits](#when-a-preview-call-waits)), or a call that drew no frame at all. A present waits on the platform for a free buffer, and, once it finds a resize, for the platform to take the surface's new size, and no longer than that second for either. A surface whose consumer takes no frame, as a view's off screen, can hold that configure past it: the present that found the resize then answers `Presented.SKIPPED` — `present` returns, as for any frame the surface did not take — in place of the `GpuException` whose reason is `SURFACE_CHANGED`, every present after it answers the same at once until the platform has taken the new size, and the present after that takes a frame as any present does. A detach does not wait for such a configure either, but until the platform answers it the window is still the platform's: an attach of the same window meanwhile can be refused with `SURFACE_REFUSED`, while another window attaches as ever, and the same window attaches again once the platform has answered.

### Several surfaces

One engine previews into several surfaces at once, each in a slot of its own beside the default slot the calls above act on. The core engine's `attachPreviewSlot(surface, alpha, turn)` attaches a surface into a new slot, asking for its alpha as `attachPreview` asks, and answers a `PreviewSlot`. `present(handle, params, turn)` and `presentShown(handle, params, turn)` draw into that surface alone, so presents that alternate between two surfaces need no attach between them; `detachPreview(handle, turn)` lets that surface go and leaves every other slot drawing; and `holdsPreview(handle, turn)` answers, from the engine, whether the slot still holds its surface. The calls that name no handle, `EffectsEngine.preview` among them, act on the default slot alone, as they always have, and `hasPreviewSurface` and `holdsPreview(surface)` answer for it alone. A window is in one slot at a time: a `Surface` whose window another slot of the engine holds, the default slot included, is refused with `InvalidParamsException`, whose `detail` names the slot that holds it.

Each slot costs one swapchain on its surface: the buffers of the surface's size the window keeps for the engine to draw into, held until the slot is let go. So an app lets go of what it no longer shows, with `detachPreview(handle)`, or with `handle.close()`, which hands the engine the same detach without waiting for it. The slot is held by a native claim the handle owns from the moment the engine made it, so an attach that ends cancelled or refused leaves no slot held, and a handle the app drops without either lets its slot go only once the garbage collector finds it, which may be long after its surface left the screen. A slot is let go too when the GPU goes, at `suspendGpu` or a lost device, and at `shutDown`: after `resumeGpu` every handle answers not held, and the app attaches each surface again, which answers a new handle. A handle whose surface's consumer is gone, as an image reader's is once the app closes it, answers not held, without throwing, and the app attaches the surface that replaces it by a new handle. `PreviewSlot` states a slot's life in full.

Presents into several surfaces share the engine's one thread: each renders its own frame, one after another in the order they were made, so drawing two surfaces costs two renders, and a present that waits, on its surface for up to the engine's second or for the GPU, holds up the presents behind it.

### What the engine keeps in memory

A frame shown again takes its processed layers and its footage frames from memory, where the engine keeps them within one budget, and the least useful go first once it is full. The budget follows the phone's whole memory: all but 2.5 GiB of it is kept back for the system and the other apps, in whole gigabytes, at least 3 and at most 6; four fifths of the rest is the budget, half of that where the phone was short of memory as the engine started, and never less than 192 MiB. An app changes what is kept back with `exec` of `prefs.set` and the key `memory.ramReservedGb`, in whole gigabytes, and its value wins: no project carries a setting, and what another engine of the app keeps back changes nothing for this one. It stands until the engine is shut down, since the engine saves no settings, or until `prefs.reset` of every setting or of the `memory` page, which gives back the phone's own figure above. The value 6, EffectCraft's own default, stands for the phone's own figure: `prefs.get` answers that figure once it is set, but a step of the same `engine.batch` still reads 6. An app that wants the kept layers at their least sets more.

Two engines in one app share one budget, the budget of the one called last. The kept layers do not stand in an export's way: where they leave too little memory for its frame, as many as it lacks are let go before it begins, all but those another render is using at that moment, and it is refused only where that is not enough. Such an export begins once Android counts that memory as available, which is at once as a rule. Where another app has taken some of it, the rest of the layers are let go of too, and the export is refused where that is not enough either. So an export whose frame never fits is refused after about a second where layers were let go of for it, after about two where they were both times, and at once where none could be. Right after another export each may take up to a second more.

While an export runs, the kept layers take no more memory than there is past all that the export may take, whatever the budget, so that they do not take what its frames count on. An export renders no more frames at once than the memory there is for it and them holds past a third of it, or past their whole budget where that is less, but one at the least: the layers of a picture that stands still then find a place, and are rendered once and not again on each frame. It renders more only where the caches still keep every layer of its frames in flight and there is room for one frame more beside them, or where the GPU makes the room by drawing one frame at a time and not several and all that stands still keeps its place, and fewer only where that keeps finished layers that would lose their place.

Two engines' exports may run at the same time where there is memory for all that both may take on their threads. Where there is not, the one started later waits for the other to end, as a second 4K export does on most phones.

An export also runs beside the preview of another engine, and the memory decides how each is made. A preview is never refused for an export. Each of its frames is counted before the GPU draws it, and where the memory does not hold what it takes there, as with three blurred 4K layers beside a 4K export on a phone with little memory, the CPU makes the layers that stand still and the GPU puts them together, or the CPU draws the whole frame. Such a preview shows fewer frames a second until the export has ended. An export begun while the preview plays needs the memory its frames leave. Where that does not hold a frame of the export, as with three blurred 4K layers there begun before it, or one whose blur changes with every frame, it waits up to four seconds for the preview to end, or up to eight where a frame of it is still being drawn by then and it cannot yet tell what such frames take, not counting the platform's slowest answer about the memory, with progress 0 of 0, and is then refused before anything is written, in words that name the preview. Those are times of waiting: an app that sets a limit of its own by them can stop an export just before it is let in. So an app stops a heavy preview as it asks for an export in another engine. While another engine has the GPU an export also leaves it room for a frame, and may take a little longer for that.

An export that waits can be stopped as at any other time.

### When a preview call waits

The engine runs one call at a time, in the order the calls were made, so a preview call — `attachPreview`, `attachPreviewSlot`, `present`, `presentShown`, `detachPreview`, `hasPreviewSurface` and `holdsPreview` on the core engine, with a handle or without, and `EffectsEngine.preview` and `endPreview` over them — waits, and so does the request that prepares a frame, `EffectsEngine.previewRequest` or the core engine's `request` and `requestToNative`:

- behind the call the engine is running when it is made, until that call ends;
- behind every call made before it that the engine has not run yet;
- for a long job — `export`, `template.render` or `contentFill.generate`, each a method that reports progress — for the job's whole length, whether the job was running when the call was made or was made before it, though while the job still waits for a GPU that is starting, an attach, a detach or `hasPreviewSurface` with no preview ahead of it is answered at once;
- behind the preview call made before it through the same `Engine`, for `attachPreview`, `detachPreview` and `holdsPreview` of the default slot, which take turns with one another so that the window the engine remembers is the one it was handed last. The calls that take a handle take no such turn: the engine answers for each slot itself.

Each takes a `turn`. `PreviewTurn.IN_ORDER`, what a call that names none takes, waits in every one of those cases. `PreviewTurn.UNLESS_BUSY` waits in the same ones but the job's, where the call is refused with `BusyException` instead: the documentation of `PreviewTurn.UNLESS_BUSY` says when, and what a call refused so leaves as it was. The app keeps showing its last frame and asks again. Nor does an `attachPreview`, `detachPreview` or `holdsPreview` on `UNLESS_BUSY` wait out a job for one ahead of it through the same `Engine`: while that call has not ended, it asks the engine every tenth of a second whether a job holds it up, so it is refused within two tenths of a second and the job's report. A typed preview, `EffectsEngine.preview` with a surface, is an attach then a draw, so a `BusyException` on its draw leaves its attach in place, and asking again with the same surface completes the draw. Once its turn has come, a present waits on the platform no longer than the engine's second at each step, as the core's `presentShown` above says, whether or not the surface's consumer takes its frames. `PreviewSlot.close()` takes no turn and waits for nothing: it hands the engine the slot's detach, which waits as an `IN_ORDER` call does, before it returns, from any thread, a progress report's or a task handler's too, so every call made after it finds the slot let go.

Before it renders, a present waits until the GPU has no more than one of the engine's presents before it left to finish, into whichever surface, so that previews asked for as fast as they are answered hold the memory of two frames at most. Where a second frame as large as the last would leave the device less than 1.5 GiB, the present waits for that one too, and they hold the memory of one. It waits for no other engine's work: each has a GPU device of its own. Where the GPU has not finished within five seconds, the present renders nothing, a frame the surface did not take, which `presentShown` answers `Presented.SKIPPED`. Asking again waits again.

A frame made of several calls takes one `turn` in all of them. An app that sizes its surface by `previewRequest` asks that first, so during a long job it is the call that meets the job: on `UNLESS_BUSY` it is refused there, before a surface is made or attached, and in order it waits out the job there, and the frame is drawn once the job has ended. A request asked in order ahead of a present that does not wait still waits out the whole job, so the refusal the present would have given never reaches the app. `frame`, `frameBitmap` and `frameHardwareBuffer`, which render a frame for the app to draw itself, take no `turn` and wait in order.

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

`onProgress` hears frames done, frames total, and — when the engine can estimate it — the seconds left. A cancel that reaches the call while the export runs ends the call as a cancelled coroutine, even where the export had finished as the cancel came: the engine looks for the cancel once more as the export ends, and deletes the file, unless it has taken an earlier one's place. Only a failure of the engine's own stands, as the cause the cancel carries. A cancel that comes in the instant after, with the engine's answer on its way to the coroutine, ends the call as cancelled too, and the call deletes the finished file likewise before it ends. A cancel that comes once the call has returned changes nothing, and the file is then the app's, whatever becomes of the coroutine. The engine writes only inside the folder `Folders.container` names, which `Folders.appDefault` makes the app's internal data folder, `dataDir`. So an export's output is a temporary path of the app's in there, under `cacheDir` say: one on external storage, as `getExternalFilesDir` answers, is refused with an `IoException`. Render there, and once `export` has returned, do something with the file, usually move it to the gallery. Two engines may export into one folder at once, each to files of its own ([background-exports.md](background-exports.md#two-engines-one-folder)). A cancelled or failed export leaves no file of the item it stopped: the engine deletes what it had written before the call ends as a cancelled coroutine, or throws the export's own exception, unchanged. An export also fails, unless its request says `allowMissing`, with `CommandFailedException` in the engine's words, which name the file, where footage it shows gives no picture part way: a movie that cannot be decoded, or a vector that cannot be drawn. Asking for the hardware encoder changes none of that, but for a picture that only an expression reads (`sampleImage`): a movie that encoder makes fails there too, where EffectCraft's encoders take the picture as transparent and render on. A file the disk would not let go of is named after that exception's message, or, where the call was cancelled, by the `IoException` that the `CancellationException` then carries as its cause, and the engine's next start deletes it. One the system kills leaves a hidden folder beside the output, which the engine's next start removes ([background-exports.md](background-exports.md)). So a file at the output means a finished render. An export renders apart and moves each file to its output once it is whole, whichever encoder makes it and with `allowMissing` too, so a file that was already there is as it was until the new one takes its place, and an export that fails or is cancelled before then, a full disk among the reasons, never touches it. An output the export still has to write that cannot be replaced, a folder, a file the app may not write or one in a folder it may not write in, fails the export before that output renders: before anything does, but for a later segment or output module, whose turn comes once those before it are at their outputs. With Skip Existing Files (`skipExisting`) a frame that is there is kept and asks nothing of the folder it stands in, so a sequence whose every frame is there finishes in a folder the app may not write in; one that has gone by the time the others are drawn, or is no file any more, fails the item, since the sequence would lack it. The frames of a sequence move one after another, so an export over earlier ones that fails as they move can leave new frames beside earlier ones ([background-exports.md](background-exports.md) says how to tell). An export over an earlier file needs room on the disk for both. A queue that fails at one item still renders the others, and a queue that is cancelled has finished the items before the one it stopped: either keeps the files of those that finished, and `renderQueue.list` gives each item's `status` and, for a `Done` one, its `last_output`. A single export that is cancelled, and any export that panics, keeps no file but one that has taken an earlier file's place. So once a cancelled call has ended with no such `IoException`, its output path holds nothing or a whole file: where a file stood there before the call, that file as it was, or the finished new one where the cancel came once it had taken its place; where another export has finished at the path meanwhile, that export's; and where anything else has put a file there, that one, unless it came in one of the two short moments that [background-exports.md](background-exports.md) names. So an app that wants the earlier movie after any cancel renders to a path where nothing stands, and moves the finished file over the earlier movie itself once the call has answered. A finished content fill is not taken back: a cancel that comes in the instant after `contentFill.generate` has finished leaves the layer it added, with its frames.

An export that lacks something it needs goes on only where the request says it may. Where nothing provides an effect the export would run, as in a project made with a plug-in the app has not loaded, the call throws `CommandFailedException`, which names the effects, and nothing is written; `"allowMissingEffects" to true.jsonValue` renders without them. An effect that is off, or on a layer the export does not draw, refuses nothing. Where footage is missing the export is refused in the same way, naming the file, and it fails part way where a movie or a vector gives no picture; `"allowMissing" to true.jsonValue` renders both, without those pictures. `templates.render` takes the same two, and the `warnings` of its answer then name each layer of the template that lost an effect, beside those whose font the phone lacks. An export refused before its render starts leaves the project and its undo history as they were, and a template's leaves no instance behind, so the same call made again with the field makes one. A request for the project's own queue keeps what the engine wrote on the items it refused, since that is where an app that shows its queue reads why an item did not render.

## Commands without a wrapper

EffectCraft's desktop runs scripts; the phone build never does — the confined engine refuses every command that runs one. What an app does instead is run the engine's calls in succession: `exec` sends one command by its id, and `run` sends a list:

```kotlin
suspend fun addTitle(
    engine: EffectsEngine,
    comp: JSONValue,
    title: String,
): JSONValue = engine.exec("layer.newText", mapOf("comp" to comp, "text" to title.jsonValue))
```

```kotlin
fun titleAndCaption(
    comp: JSONValue,
    title: String,
    caption: String,
): List<RunStep> =
    listOf(
        LayerCommands.newTextStep(text = title.jsonValue, extra = mapOf("comp" to comp)),
        LayerCommands.newTextStep(text = caption.jsonValue, extra = mapOf("comp" to comp)),
    )

/** Several commands in succession, in order: a step that fails stops the run there, and the steps before it keep what they did. */
suspend fun addTitleAndCaption(
    engine: EffectsEngine,
    comp: JSONValue,
    title: String,
    caption: String,
): JSONValue = engine.run(titleAndCaption(comp, title, caption))

/** The same steps as one undo step, through the engine's batch command. */
suspend fun addTitleAndCaptionAsOneUndoStep(
    engine: EffectsEngine,
    comp: JSONValue,
    title: String,
    caption: String,
): JSONValue = engine.engine.batchSteps(steps = titleAndCaption(comp, title, caption), label = "Title and caption".jsonValue)
```

Each command has a typed step beside its typed call, `LayerCommands.newTextStep(...)` for `layer.newText`, which takes the call's own parameters and sends the keys the call sends. `run`, and `batchSteps` of the `engine` namespace, the engine's batch command, take a list of them, which may mix in a `RunStep(command, params)` for a command no typed step covers. `run` reads every step before it runs the first, so a malformed step anywhere runs none of them; it then runs the steps in order and stops at the first that fails, throwing `CommandFailedException` naming that step, while the steps before it keep what they did. The batch runs its steps as one undo step. Before it runs, the confined engine checks every step, and refuses the whole batch, running nothing, for a step that writes or reads again the project's own file, or queues a render to an output the engine would derive from where that file sits, as a save that names no path, `file.incrementAndSave`, `file.revert` and a `renderQueue.add` that names no output do (`Confinement::check_command` in EffectCraft's `crates/automation/src/confine.rs` at the pin): such a step runs on its own. A step whose documentation puts it in `run` alone, as `batchStep`'s does, is refused only when the batch reaches it, since the engine runs no batch inside a batch (`NOT_IN_BATCH` in `crates/engine/src/cmd/batch.rs`). What a batch that fails puts back, and what it leaves, is in "Opening a project" below. Values in and out are `JSONValue`, whose cases mirror JSON; `"text".jsonValue`, `true.jsonValue` and `320.0.jsonValue` lift Kotlin values into it. A number is a `Double`: an `Int` has no `jsonValue`, so write `count.toDouble().jsonValue`. Each command namespace is an extension of the engine, so a file that writes `engine.layer` imports `io.github.christopherlinnett.craftbridge.effects.layer`. The [command reference](generated/commands.md) lists every command with its keys, types and requiredness.

Where a call takes an `ItemReference` for an item, it takes one of four forms: `ItemReference.Number`, an id, written as a number; `ItemReference.Place`, a place counted from 1, written `"#"` and the place; `ItemReference.Name`, a name, written as its text; and `ItemReference.Id`, an id alone, written `"@"` and the id. Where a call takes a `JSONValue` for an item, as a `layer` or `comp` key of a generated call does where the codegen did not find the command reading it as a reference (the [command reference](generated/commands.md) gives each key's type), `props`, `get` and `set` their `layer` and `comp`, and `frame` and `preview` their `comp`, a form's `jsonValue` is what it takes. Not every kind of item reads every form: each form's documentation says which read it, and the facade model's `referenceForms` (`rust/effects/craftbridge-effects-codegen/generated/facade-model.json`) says in full how a composition, a layer, a tracker, an effect and a mask read each one, and what each falls back to when no item answers.

## Opening a project

An opening checks the project's media before it answers. A project names each of its media, every video, image, audio file and sequence, by its whole path, and the folder an app's files sit in can move: Android documents the data path of an app moved to adopted storage as one that may change. So a call that leaves open a project it opened, by `file.open`, `file.openRecent` or `file.revert`, or began, by `file.newProject` and the other commands that start one, runs EffectCraft's own footage check to its end before it answers: the typed `open`, `exec`, `run`, an `engine.batch`, `replay` and the MCP tools alike. It does so whatever the call answers: a `run` that throws at a later step, a batch that keeps its steps, a tool's rows, or a `replay` with a line that failed, was refused or was expected to fail, leaves that project open, and checked. What the check finds, and where it looks again for media a moved project lost, sequences included, is EffectCraft's rule, not the plugin's (EffectCraft's `crates/engine/src/footage/footage_check.rs` and `crates/engine/src/cmd/relink_moved.rs` at the pin): what it cannot find is reported missing, in the `missing` flag of each item `project.summary` answers and in the list `footage.missing` answers (`summary` in EffectCraft's `crates/engine/src/cmd/query.rs` and `missing` in its `crates/engine/src/cmd/relink_moved.rs` at the pin), and the app relinks it. The flag says what that check found. For an image sequence that means two limits: a sequence counts as found while any one of its frames exists, its missing frames rendering as placeholders, so the flag does not detect a sequence that lost only some of its frames; and once the project has moved, a sequence is looked for again only through its first frame's stored path, so one whose first frame is gone is reported missing even when other frames sit under the new folder (`available` in EffectCraft's `crates/engine/src/footage/footage_check.rs` and `find_moved` in its `crates/engine/src/cmd/relink_moved.rs` at the pin). `project.summary` and `footage.missing`, read after the call, answer what the check found; what the call itself answers is from before the check: the `open_project` tool's reply, and a read the call makes itself, such as a `project.summary` inside a `run` or an `engine.batch`. The check makes no undo step and keeps a saved project clean, and the call answers its own command's answer. The check runs inline, so its findings are written before the call answers and every read after the call sees them.

The check looks under the project's own folder alone, so before it runs the opening follows the app's other files itself. Each start of an engine records where the app's container and its bundle folder are, in `former-roots.json` in the config folder. An opening names each file of the project's media that lay below a path either has had, and is not where the project names it, at the same place below the path that root has now, when a file is there. So a saved project may name, and still finds after an update, or once the app has moved to adopted storage:

- a file anywhere in the app's container: under the project's own folder, elsewhere, or among the staged copies, which hold the media of a template, a Lottie file or a vector file imported from the bundle folder;
- a file read straight from the bundle folder, while that folder keeps its name and holds a file at the same place. An app that unpacks each version's assets apart keeps the last name the same, as in `v1/assets` and `v2/assets`, and deletes the old folder before it starts the engine.

A bundle folder is told by its name alone, so engines that share one config folder and have a bundle folder each give those folders different names, and each engine follows its own. A start that finds two folders of one name cannot tell another engine's from the app's own old one. So the record marks that name, and while it does no start follows a file out of a bundle folder of it, since it could take another file at the same place for the one the project names. A file in the container is still followed with the container, and a bundle folder with a new name is followed again from then on. What no start can see is two engines whose bundle folders have one name but never both stand when one of the engines starts. Each start then looks like that of an app that was updated, and the engine takes the other's former folder for its own.

Every other path is left as the project names it: one outside both roots, such as another app's or another volume's, and one with no file at its new place. The check then looks for it beside the project, by EffectCraft's rule above: it tries the last one to four parts of the path, the file's name among them, under the project's own folder. So it can find another file of the same name there, and it does not find one that lies deeper. What neither finds is reported missing, and the app relinks it.

Following a root makes no undo step and no unsaved change, as the check makes none, so the project's file keeps the old paths until the app saves it. It runs only before the check: a step that follows the opening in the same call still finds the media where the file names them, and a call that answers unchecked leaves them there, so the app opens the file again in a call of its own. A call that checks writes what it found into every state its own edits left in the undo history too, so an undo, a redo or a jump in the history after it leaves each medium where the opening found it, and each missing one told as missing.

The record reaches only so far, and past it an opening has the check alone, as every other path has: it tries the last one to four parts of the path, and the app relinks what it does not find:

- It begins at the first start of an SDK that keeps it, so a move before that start is not in it.
- It holds the newest 512 places, which are 256 updates that each move both roots. A project last saved before the oldest of them, and not since, names places it no longer holds. The mark of a bundle folder's name that two folders had is one of the 512 too: once it is gone, the name begins a new history with none of the folders it had before.
- A record that cannot be read, because it is damaged, too long or no plain file, is left as it is: the engine starts and follows no root. One that cannot be written, on a full disk or while another engine keeps it locked, is left as it is too: the engine starts and follows the roots it holds. Either way the start does not record where the roots stand, and each later start tries again. A damaged record stays until the app removes the file.

A restore to a new device brings back no staged copy: `Folders.appDefault(context)` keeps them in the files Android never backs up. A project restored from a backup reports the media it names there as missing, and the app imports their source again or relinks them.

A project the call saved to another file after it opened it (`file.saveAs`, `file.incrementAndSave`, and `file.save` given a `path`) is checked too, and the check looks beside the file the project then stands at. One the call began names media of its own when it began on the project the settings name as the template of new ones, or when a saved project was imported into it, and those are followed and checked where they are named; it has no folder to look in beside itself until it is saved. A call answers unchecked when it opened and began no project, or only in an atomic `engine.batch` that failed, which puts the project it replaced back; and when such a batch left the session at a file other than the open project's, or at none, and the call did not save the project after it (below). The app then runs the check itself and waits for it, as an opening does, once the session stands at the open project's own file (below): `engine.footage.check(wait = true.jsonValue)`.

An `engine.batch` that fails, `batchSteps` among them, puts back the project, its history, its editor state and, unless a step set it anew, what the project was last saved as, when it is atomic, as it is by default, and nothing else (`batch` in EffectCraft's `crates/engine/src/cmd/batch.rs` at the pin); one that is not atomic keeps the steps before the one that failed. A save sets anew what the project was last saved as, and so do an opening, a new project and, where the project has no unsaved edits, a footage check or a reload of changed footage that finds its media changed (`Session::mark_saved` in `crates/engine/src/session/edit.rs`). The project put back is then held against what that step left, so it can read as one with unsaved edits (`dirty` in `project.summary`) though its own file holds it as it is. What a step did outside those stays done until EffectCraft takes it back too. A file a step wrote stays written: a save to a path inside the batch keeps on disk what the batch had made before it saved, which the session no longer holds. And the session can stand at a file other than the open project's: the batch does not put back the file the session stands at, which an opening inside it moved (`Session::path` in `crates/engine/src/lib.rs`, which the opening sets through `Session::replace_project` in `crates/engine/src/session/edit.rs`). A footage check looks for the media under the folder of that file, and a save that names no path writes the open project over it, so an app saves the project to its own file, by its path, before it runs one. That save writes the project as the batch restored it, with any edits it held that were not yet saved, to that file; whether to save is the app's choice.

## Background tasks

A command started in the background, such as `file.import` with `background: true`, lands by itself, as it does in EffectCraft's desktop app: the engine applies the finished task to the document on its own thread, with no call from the app, within one progress beat (100 ms) of its finishing, or as soon as the call the engine is answering then has ended, since nothing lands during a call. `jobs.list` then lists it under `finished`, as it lists a task it applied itself, so an app reads `jobs.list` to show a task's progress, never to make it land. EffectCraft's render queue and its analyses (`track.*`, `roto.*`) are no such tasks: their own commands answer how they stand.

`Engine.listenForTasks` (`effects.core.listenForTasks { event -> }`) hands its handler each event of the app's background work from then on, a `TaskEvent`. `TaskEvent.Landed` is a task that landed, told once, with its `record` as JSON text: the record `jobs.list` lists under `finished`, with its `id`, `kind`, `label`, `status` (`done`, `cancelled` or `failed`), `message`, `result` and `seconds`. It hears every task that lands, whatever applied it: the engine's own beat, a call such as `jobs.list` or `jobs.wait`, or a command that waited for its task. EffectCraft keeps the records of its newest 50 tasks alone, and the engine reads them after each call and at each beat; when 50 or more land between two of those reads, in one call that waits for that many tasks or within one beat, the oldest may have gone before they were read, and the engine cannot tell whether any did. The handler is then told `TaskEvent.Missed`, once, before the records that were kept, so it knows its count of tasks may be short; what a missed task did is in the document, not in any record. The handler runs on the engine's thread, between two calls, so it returns quickly. Tasks land whether a handler is set or not, and one that landed before the handler was set is not handed to it. The call waits its turn as every call does, so one made during an export takes hold once the export has ended, and once `listenForTasks(null)` has returned, the handler it replaced hears nothing more; nothing is heard once the engine has shut down. A handler that throws misses that event alone.

## Project identity

An id — a composition's, a layer's, a property's — starts again from the first one when the engine replaces the project: opening a file, even the one already open, starting or closing a project, reverting to the saved file, the recent opening, a template made new and a tutorial step that opens a project are replacements, and none can be told from an edit by anything else about the reply. So every reply that reads the document's state answers the project's identity beside the document it describes: `projectEpoch`, one number EffectCraft counts its replacements with, sits beside what `info` answers and beside the trees `props` and `get` answer, through the engine's typed calls and through its generic door alike. It holds one value for a project's life — through saves and saves-as, undos, redos, moves through the history and a purged history — and takes a new value at every replacement and at nothing else, so one number compared says whether the ids an app holds still describe the open project. A call refused before it reached the engine replaced nothing: a refusal answers with the same identity as the read before it.

## Big replies

A reply can be answered where it lies, instead of copied. `requestToNative`, a call of the core engine an
`EffectsEngine` holds as `core`, asks for one request the way `request` does — its `method` by name, its
`params` as JSON text and its `turn`. The two answer `commands`, `exec`, `get`, `info`, `new`, `open`,
`previewRequest`, `props`, `replay`, `run`, `save`, `saveAs`, `set`, `template.open`, `template.setMedia` and
`timings`, whose keys the [command reference](generated/commands.md#engine-requests) lists. A command is none of
these: `exec` runs it, by its id.

```kotlin
suspend fun fontsInNativeMemory(engine: EffectsEngine): NativeReply = engine.core.requestToNative("exec", """{"command":"text.fonts"}""")
```

The call answers the reply's UTF-8 in native memory, as a `NativeReply`: `size()` bytes beginning at
`address()`, which no heap of yours holds the whole of. Read them where they lie — with JNA,
`Pointer(reply.address().toLong()).getByteBuffer(0, reply.size().toLong())` gives them as they stand — and ask
it only of commands whose reply your code carries onward as native memory, since nothing about it is a Kotlin
string until you make one, and making one defeats the door. A `ByteBuffer` holds at most `Int.MAX_VALUE` bytes,
so a reply larger than that is refused with `InvalidParamsException`, in the same words `request` refuses it
with.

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

Everything the engine can refuse you with is a `CraftException`: bad parameters (`InvalidParamsException`), a command that failed (`CommandFailedException`, naming the step of a `run`), a missing item (`NotFoundException`), something this phone or build cannot do (`UnsupportedException`), disk trouble (`IoException`), GPU trouble (`GpuException`), a preview call or a request that would not wait for a long job (`BusyException`, above), and `InternalErrorException` for anything else — never a crash. A call stopped from elsewhere, as by `shutDown`, answers `CancelledException`; a call whose own coroutine was cancelled ends as that cancel, a `CancellationException` whose cause is the engine's answer, so the scope it runs in reads it as the cancel it is. Each exception's `message` is the engine's own words. The sample's export service tells a stopped export from a failed one:

```kotlin
} catch (stopped: CancellationException) {
    host.exportIs(ExportState.Stopped)
    throw stopped
} catch (failure: CraftException) {
    host.exportIs(ExportState.Failed(failure.message.orEmpty()))
```

## Testing on the host

A binding's tests, or an app's, can hold their code to what the SDK answers with no emulator. The conformance runner's `--answers`, which `tools/answers.sh` builds and a CraftBridge release carries beside its libraries, makes each engine call through the native call `EffectsEngine.core.request` makes and answers it on a line: the reply `request` returns, or a refusal as the row of the `CraftException` it throws and that exception's `message`. [conformance/effects/README.md](../conformance/effects/README.md#answering-a-call-as-the-sdks-do) says what each line it reads and writes holds.

## When the app leaves the foreground

An export longer than a few seconds needs a foreground service on Android — and, beside it, a partial wake lock: a service keeps the process alive but not the CPU awake. [background-exports.md](background-exports.md) holds the recipe.

## Credits the app carries

The AAR carries no notice of its own. Whenever `rust/Cargo.lock` lists `jpeg-encoder`, the native library holds code derived from the Independent JPEG Group's software, and an app that ships it carries that Group's credit in its own documentation, and, where it ships any of that code's source too, the IJG licence with it and a note of every change made to the original files: [NOTICE](../NOTICE) gives the wording and what else that licence asks.

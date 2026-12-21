# EffectCraft conformance corpus

The scenarios (T1–T26 of the plan, §28) that every platform will run against the EffectCraft command line, which is the oracle, together with their fixtures (`fixtures/`) and the running example's template recipe, `birthday-card.jsonl`, which `tools/birthday-card.sh` replays with the oracle into the template every sample bundles. The data here belongs to no platform: the desktop runner (`rust/effects/craftbridge-effects-conformance`), the Swift tests (`ios/sdk/Tests`, which run the plug-in's side of each scenario on the iPhone simulator) and the Android instrumented tests (`android/sdk/effects/src/androidTest`, which run it on the Android emulator, the build packing this folder into the test APK as it is) all read it, so a scenario is written once. Each of the three refuses a key or a kind it does not read, so a key, a kind or a comparison the corpus gains is read by all three (`corpus.rs`, `Corpus.swift`, `Corpus.kt`) in the same change. T1 to T22 and T24 to T28 are here, T22 on the plug-in alone, since the command line stops a render only by being killed, T25 on the plug-in alone, since the command line has no request that fits a frame in a box, and T27 and T28 on the plug-in alone, since what they check is the plug-in's own: the project identity its answers carry, and the instance `template.open` answers and the `template.setMedia` that sets a media control of it. T22 is deterministic only on the desktop, where the runner holds the export until the stop reaches it. On a device it is bounded: the SDKs cannot hold an export, so it renders on while the stop made at the engine's beat is on its way, and the stop is judged by the render queue's record (`UserStopped`), so a device that renders the export before the stop arrives reports a race, and never passes.

`corpus.toml` holds the scenarios, and its header says how one is written: steps (one oracle invocation each, and the calls that make the same step on the plug-in) and what is checked after them, on the oracle and on the plug-in, whose output and files a comparison holds against the oracle's. The desktop runner starts each side as a process in one cleared environment that holds only its own configuration folder, so nothing in the shell running it, such as fonts in `HOME`, thread counts or GPU switches, changes what either renders. It compares what the two produce with each other and with what the corpus says they must, and for an encoded export applies D-12: the same frame count and size, and every decoded frame within 40 dB PSNR. A frame the GPU renders is held to the compositor's own tolerance against the CPU's. A PNG sequence is held to the same files byte for byte, a GIF to the same decoded frames pixel for pixel, and a cancelled export to no file left behind.

The oracle is the official EffectCraft command line at the pinned revision, built by `tools/oracle.sh`. The gate's `conformance` stage builds it and runs the runner; by hand:

```sh
tools/ci.sh conformance
# or
(cd rust && cargo run -p craftbridge-effects-conformance -- --oracle "$(../tools/oracle.sh)" --scenario T5)
```

`baseline.toml` is not part of the corpus: it is the per-device baseline of the running example (plan §9, §29, V5). It defines what the Swift real-app test (`RealAppBaselineTests`) and the Kotlin instrumented check (`BaselineOnDevice`) measure, the names of their figures (the costs a release is flagged on, on every platform but those a figure's `unheld_on` names, and the conditions each run was made under, each marked by a `condition` that says what a run must read of it for a release to be compared on that run) and the one line each prints (the figures, then every warm preview repeat), how a release is compared with the record, and it holds the record of those figures on each acceptance phone, which the release script reads, beside the figures the owner measured of a release, which `cargo xtask release-figures add` writes from each run's output and `cargo xtask release-figures judge` judges by that same rule. The Swift tests check that a record is complete (`BaselineTests`). The measurement is only a baseline when it ran alone, in an app of its own, on a quiet phone, so the Swift test runs only on the device runner or where `CRAFTBRIDGE_BASELINE=1` in its environment asks for it (`TEST_RUNNER_CRAFTBRIDGE_BASELINE=1` through `xcodebuild test`), and never beside the gate's other suites.

`references/generated/references.json` is not part of the corpus either: it lists every item reference the corpus's calls write, once each, with the form of `ItemReference` that writes it, and `cargo xtask generate` writes it from the corpus and the API surface (`craftbridge-effects-codegen corpus-references`). The Swift tests and the Android instrumented checks make each reference with their SDK's own form and hold the text it writes to the corpus's, so a change to the corpus that adds a reference, or drops the last use of one, changes the list too, and the gate's `generated` stage fails until `cargo xtask generate` has written it again.

## Answering a call as the SDKs do

`craftbridge-effects-conformance --answers` answers engine calls on the host as the SDKs answer them, so a binding's tests can hold its code to what the SDKs answer, refusals in their kinds, with no device. `tools/answers.sh` builds it and prints its path, and a release carries that build beside the libraries.

It starts the engine an app starts, through `start_effects_engine` as both SDKs start theirs, with the folder it is started in as the container and every working folder inside it, rendering on the CPU, with plug-ins off. It reads calls on standard input, one a line: a method of the engine's request table, a space, and the parameters as JSON text on the rest of the line, which reach the SDKs' request door (`EffectsEngine.requestJSON` in Swift, `Engine.request` in Kotlin) as written. It answers each call on one line of standard output before it reads the next, as that door answers it:

- a reply is the JSON text the door returns;
- a refusal is `{"refused":{"kind":…,"message":…}}`: `kind` is the name of the refusal's row of the mapping table, the name of Swift's `CraftError` case (Kotlin's exception for the row is that name and `Exception`, and `InternalErrorException` for `Internal`), and `message` is the sentence both SDKs give the refusal, Swift's `errorDescription` and Kotlin's `message`.

Every call is made on the one engine, so a call meets what the calls before it made. A method the request door does not answer, `export` among them, is refused as the door refuses it. When its input ends the engine shuts down and the runner ends with 0; whatever stops it answering, an engine that does not start or shut down, a call it cannot read or an answer it cannot write, ends it with 2, the reason on standard error.

```sh
answers="$(tools/answers.sh)"
cd "$(mktemp -d)" && printf '%s\n' 'run {"steps":[{"command":"comp.new"}]}' 'exec {"command":"comp.info","params":{"comp":9}}' | "$answers" --answers
```

```text
[{"command":"comp.new","result":{"comp":1}}]
{"refused":{"kind":"NotFound","message":"no composition 9"}}
```

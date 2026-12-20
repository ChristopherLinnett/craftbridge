// The error every engine call throws, and the words it shows the app's user.

import CraftBridgeFFI
import Foundation

/// The error every engine call throws: one case for each row of the core's mapping of failures, each
/// carrying the words of whoever met the failure, the engine's for a command and the system's for a
/// file. New failure kinds join this SDK as releases refuse more shapes of mistake, and a `switch`
/// over a caught `CraftError` that lists every case and carries no `default` lets a later release's
/// new case reach an app that named only what it knew: an app's match keeps a `default` answering
/// whatever it does not name. But the SDK's own refusals are types of their own, not cases of this
/// enum, and no `default` over the enum sees one: an app that must handle every failure keeps a
/// generic `catch` after its `CraftError` clauses, and that catch answers every refusal it did not
/// name with a clause of its own.
public typealias CraftError = CraftBridgeFFI.CraftError

extension CraftError: LocalizedError {
    /// The sentence the app's user sees, in the core's own words, read from the core so no second copy of
    /// them can fall out of step: a case's text as it came, a failed command's name before its text and
    /// its step after, and `cancelled` for a cancelled export.
    public var errorDescription: String? { craftErrorMessage(error: self) }
}

/// Why a GPU preview refused an attach or a present, which says what the app does next, as the iOS guide's
/// table does. The type is UniFFI's own, declared in the bindings module, which is no product: the name
/// here is the one a package outside this one writes it by.
public typealias GpuRefusal = CraftBridgeFFI.GpuRefusal

extension CraftError {
    /// Why a GPU preview refused the attach or present that threw this error: the reason the core reads in
    /// a ``CraftError/Gpu(detail:)``, and `nil` for every other case. A `Gpu` thrown by another call, or
    /// made by the app itself in words the core does not know, reads ``GpuRefusal/deviceError``.
    public var gpuRefusal: GpuRefusal? { craftErrorGpuRefusal(error: self) }
}

extension CraftError {
    /// The project a value holding ids was opened in has been replaced, so those ids now name another
    /// project's items, or nothing: the SDK's own guard answers with this before it sends anything,
    /// because after a replacement an id can stand for a different item than the one it named. Beside
    /// the mapping table's rows, which only the engine answers with: no call over the boundary made
    /// this failure, and its words are the SDK's own, kept nowhere else — the sentence is the one its
    /// Kotlin sibling gives, so an app's user hears it the same on either platform. What it says is
    /// that the project is gone, not where the open that made the value put its import: an open a
    /// replacement overtook may have imported into the replacing project, and nothing here undoes
    /// that — an app that cares reads the compositions now in the project, for what an earlier open
    /// left, before opening again. A caller catches it by its own clause,
    /// `catch let error as CraftError.ProjectReplaced`, or by a generic `catch` of any `Error`: it is
    /// a type of its own, not a case of `CraftError`, so a `catch` of `CraftError` alone lets it
    /// through.
    public struct ProjectReplaced: LocalizedError {
        /// Why the call was refused, in the SDK's words — which is also the sentence its user sees.
        public let detail: String

        /// Makes the refusal from the words its user is told.
        public init(detail: String) {
            self.detail = detail
        }

        /// The sentence the app's user sees.
        public var errorDescription: String? { detail }
    }
}

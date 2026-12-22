// The error every engine call throws, and the words it shows the app's user.

import CraftBridgeFFI
import Foundation

/// The error every engine call throws: one case for each row of the core's mapping of failures, each
/// carrying the words of whoever met the failure, the engine's for a command and the system's for a
/// file. New failure kinds join this SDK as releases refuse more shapes of mistake, and a `switch`
/// over a caught `CraftError` that lists every case and carries no `default` lets a later release's
/// new case reach an app that named only what it knew: an app's match keeps a `default` answering
/// whatever it does not name.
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

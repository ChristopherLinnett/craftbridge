// How an object of the app's reaches one of the engine's attaches: as its address, with no retain of Swift's.

/// Hands `attach` the address of `object` as the integer the engine's attaches take, and answers what `attach`
/// answered once it has. The address carries no retain: the engine takes one of its own for as long as the object
/// is its target (plan §20), so a retain taken here would never be given back. The address alone keeps nothing, so
/// `object` is kept alive until `attach` has answered.
@MainActor
func withUnretainedAddress<Object: AnyObject, Answer>(
    of object: Object, _ attach: (UInt64) async throws -> Answer
) async throws -> Answer {
    defer { withExtendedLifetime(object) {} }
    return try await attach(UInt64(UInt(bitPattern: Unmanaged.passUnretained(object).toOpaque())))
}

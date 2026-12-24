// A key's hash, read from the text's own memory: a hasher takes a run of bytes in one call through a pointer alone.

extension JSONKey {
    /// Hashes the bytes `==` compares, the text's UTF-8. A `String` has one hash for all its spellings, by which an
    /// object with many spellings of one `String` for keys would look for each among all the others.
    public func hash(into hasher: inout Hasher) {
        var text = text
        text.withUTF8 { hasher.combine(bytes: UnsafeRawBufferPointer($0)) }
        // No UTF-8 holds this byte, so it says where the key ends, as a `String`'s own hash says it.
        hasher.combine(0xFF as UInt8)
    }
}

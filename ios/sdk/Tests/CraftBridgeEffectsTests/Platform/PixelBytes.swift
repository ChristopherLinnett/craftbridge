// The tests' reads of memory a system call owns, a pixel buffer's rows or one of its pixels and a bitmap
// context's, as plain bytes; Apple's own conversion of straight pixels, which writes into the bytes it is
// handed, and its vector functions, which compare two pictures' bytes; and the pixel buffers the tests make, written
// through their own memory.

import Accelerate
import CoreGraphics
import CoreVideo
import Metal
import Testing

/// `straight`, `width` by `height` pixels of straight red, green, blue and alpha, as Apple premultiplies them
/// (`vImagePremultiplyData_RGBA8888`) and orders them for a `kCVPixelFormatType_32BGRA` buffer
/// (`vImagePermuteChannels_ARGB8888`): what the core's own `Bgra8Premultiplied` conversion must write, made
/// by a hand other than the core's. Nothing when either call fails.
func applePremultipliedBGRA(of straight: [UInt8], width: Int, height: Int) -> [UInt8] {
    var pixels = straight
    let converted = pixels.withUnsafeMutableBytes { bytes -> Bool in
        guard let base = bytes.baseAddress else { return false }
        var buffer = vImage_Buffer(
            data: base, height: vImagePixelCount(height), width: vImagePixelCount(width), rowBytes: width * 4)
        let toBGRA: [UInt8] = [2, 1, 0, 3]
        return vImagePremultiplyData_RGBA8888(&buffer, &buffer, vImage_Flags(kvImageNoFlags)) == kvImageNoError
            && vImagePermuteChannels_ARGB8888(&buffer, &buffer, toBGRA, vImage_Flags(kvImageNoFlags)) == kvImageNoError
    }
    return converted ? pixels : []
}

/// The `width * 4` bytes of each of `buffer`'s `height` rows, with the padding that ends each row left out.
func bytes(of buffer: CVPixelBuffer) -> [UInt8] {
    CVPixelBufferLockBaseAddress(buffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(buffer) else { return [] }
    let stride = CVPixelBufferGetBytesPerRow(buffer)
    let row = CVPixelBufferGetWidth(buffer) * 4
    var bytes: [UInt8] = []
    for line in 0..<CVPixelBufferGetHeight(buffer) {
        bytes += UnsafeRawBufferPointer(start: base + line * stride, count: row)
    }
    return bytes
}

/// The four bytes of the pixel at (`x`, `y`) of `buffer`, a buffer of four bytes a pixel, in its own order: one
/// pixel, where ``bytes(of:)`` copies every row. None when the buffer has no such pixel or no memory to read.
func pixel(of buffer: CVPixelBuffer, x: Int, y: Int) -> [UInt8] {
    CVPixelBufferLockBaseAddress(buffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
    guard (0..<CVPixelBufferGetWidth(buffer)) ~= x, (0..<CVPixelBufferGetHeight(buffer)) ~= y,
        let base = CVPixelBufferGetBaseAddress(buffer)
    else { return [] }
    return [UInt8](UnsafeRawBufferPointer(start: base + y * CVPixelBufferGetBytesPerRow(buffer) + x * 4, count: 4))
}

/// The bytes of `image` as a bitmap of the same layout holds them after Core Graphics drew it there: the
/// image's own pixels, read by the system rather than by whoever made the image.
func drawn(_ image: CGImage) -> [UInt8] {
    let layout = CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
    guard
        let context = CGContext(
            data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
            space: image.colorSpace ?? CGColorSpaceCreateDeviceRGB(), bitmapInfo: layout),
        let base = context.data
    else { return [] }
    context.setBlendMode(.copy)
    context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
    return [UInt8](UnsafeRawBufferPointer(start: base, count: image.width * image.height * 4))
}

/// The rows of a picture of `width` by `height` pixels as red, green, blue and alpha with nothing between them:
/// `bytes` holds `rowBytes` to a row and `channels` to a pixel, three without an alpha or four, and an `opaque` picture
/// is given full alpha whatever its fourth byte holds. Nothing when `bytes` are too few or Apple's call fails.
func rgba(_ bytes: Data, width: Int, height: Int, channels: Int, rowBytes: Int, opaque: Bool) -> [UInt8] {
    guard width > 0, height > 0, bytes.count >= (height - 1) * rowBytes + width * channels else { return [] }
    var pixels = [UInt8](repeating: 0, count: width * height * 4)
    let failure = bytes.withUnsafeBytes { bytes in
        pixels.withUnsafeMutableBytes { pixels in
            let (rows, columns) = (vImagePixelCount(height), vImagePixelCount(width))
            var from = vImage_Buffer(
                data: UnsafeMutableRawPointer(mutating: bytes.baseAddress), height: rows, width: columns,
                rowBytes: rowBytes)
            var into = vImage_Buffer(data: pixels.baseAddress, height: rows, width: columns, rowBytes: width * 4)
            let flags = vImage_Flags(kvImageNoFlags)
            guard channels == 4 else {
                return vImageConvert_RGB888toRGBA8888(&from, nil, 255, &into, false, flags)
            }
            // The mask names the channels to overwrite, the last of the four by its lowest bit.
            return opaque
                ? vImageOverwriteChannelsWithScalar_ARGB8888(255, &from, &into, 0b0001, flags)
                : vImageCopyBuffer(&from, &into, 4, flags)
        }
    }
    return failure == kvImageNoError ? pixels : []
}

/// `count` of `bytes` as numbers Apple's vector functions work on, the one at `first` and every `step`th after it. Not
/// by vDSP's own call for it, which takes a test built for debugging many times as long.
private func numbers(_ bytes: [UInt8], from first: Int, every step: Int, count: Int) -> [Float] {
    var numbers = [Float](repeating: 0, count: count)
    bytes.withUnsafeBufferPointer { bytes in
        guard let base = bytes.baseAddress, count > 0, first + (count - 1) * step < bytes.count else { return }
        vDSP_vfltu8(base + first, step, &numbers, 1, vDSP_Length(count))
    }
    return numbers
}

/// Whether every pixel of `pixels`, four bytes each with the alpha last, is opaque.
func hasFullAlpha(_ pixels: [UInt8]) -> Bool {
    vDSP.minimum(numbers(pixels, from: 3, every: 4, count: pixels.count / 4)) >= 255
}

/// How many of the pixels of `ours` are how far from those of `theirs`, two pictures of one size with four bytes a
/// pixel: the count at each distance from 0 to 255, a pixel's being that of its furthest channel. Apple's vector
/// functions do it, since a loop over the bytes takes a test built for debugging several seconds for a picture of 4K.
func pixelsByDistance(_ ours: [UInt8], _ theirs: [UInt8]) -> [Int] {
    var counts = [Int](repeating: 0, count: 256)
    // A part at a time, since the distances of a whole picture would take many times the picture's own memory.
    let part = 4 << 18
    for start in stride(from: 0, to: min(ours.count, theirs.count), by: part) {
        let count = min(part, ours.count - start, theirs.count - start)
        let levels = [ours, theirs].map { numbers($0, from: start, every: 1, count: count) }
        let apart = vDSP.absolute(vDSP.subtract(levels[0], levels[1]))
        var furthest = [Float](repeating: 0, count: count / 4)
        apart.withUnsafeBufferPointer { apart in
            guard let base = apart.baseAddress else { return }
            for channel in 0..<4 {
                let others = furthest
                vDSP_vmax(base + channel, 4, others, 1, &furthest, 1, vDSP_Length(others.count))
            }
        }
        var distances = vDSP.floatingPointToInteger(
            furthest, integerType: UInt8.self, rounding: .towardNearestInteger)
        var found = [vImagePixelCount](repeating: 0, count: 256)
        distances.withUnsafeMutableBytes { distances in
            var plane = vImage_Buffer(
                data: distances.baseAddress, height: 1, width: vImagePixelCount(distances.count),
                rowBytes: distances.count)
            vImageHistogramCalculation_Planar8(&plane, &found, vImage_Flags(kvImageNoFlags))
        }
        for (distance, pixels) in found.enumerated() { counts[distance] += Int(pixels) }
    }
    return counts
}

/// The four bytes of the pixel at (`x`, `y`) of `texture`, in the texture's own order.
func pixel(of texture: MTLTexture, x: Int, y: Int) -> [UInt8] {
    var bytes = [UInt8](repeating: 0, count: 4)
    bytes.withUnsafeMutableBytes { into in
        guard let base = into.baseAddress else { return }
        texture.getBytes(base, bytesPerRow: 4, from: MTLRegionMake2D(x, y, 1, 1), mipmapLevel: 0)
    }
    return bytes
}

/// A `width` by `height` pixel buffer of `format` that Core Video makes over an IOSurface, or with none when
/// `surface` is false, holding 9 in every byte, so that what a test reads from it afterwards was written there.
func pixelBuffer(
    width: Int, height: Int, format: OSType = kCVPixelFormatType_32BGRA, surface: Bool = true
) throws -> CVPixelBuffer {
    let options: [CFString: Any] = surface ? [kCVPixelBufferIOSurfacePropertiesKey: [String: Any]()] : [:]
    var made: CVPixelBuffer?
    let created = CVPixelBufferCreate(kCFAllocatorDefault, width, height, format, options as CFDictionary, &made)
    let buffer = try #require(made, "Core Video made no \(width) by \(height) buffer (CVReturn \(created))")
    fill(buffer, with: 9)
    return buffer
}

/// Writes `byte` into every byte of `buffer`'s memory, the padding that ends each row included.
func fill(_ buffer: CVPixelBuffer, with byte: UInt8) {
    CVPixelBufferLockBaseAddress(buffer, [])
    defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
    guard let base = CVPixelBufferGetBaseAddress(buffer) else { return }
    base.initializeMemory(as: UInt8.self, repeating: byte, count: CVPixelBufferGetDataSize(buffer))
}

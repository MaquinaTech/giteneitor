// Draws the app icon: swift scripts/make-icon.swift <folder.iconset>
//
// A commit graph (a main line, a branch merged back and one still open) on a deep blue-violet tile, drawn with
// plain paths: SF Symbols may not be used in app icons.
import AppKit

let output = URL(fileURLWithPath: CommandLine.arguments[1])
try? FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)

func color(_ hex: Int, _ alpha: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255, alpha: alpha)
}

func render(size: Int) -> Data {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
    )!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let s = CGFloat(size)

    // macOS icon grid: an 824 pt body on a 1024 pt canvas, with room for the shadow.
    let inset = s * 100 / 1024
    let body = NSRect(x: inset, y: inset, width: s - inset * 2, height: s - inset * 2)
    let radius = body.width * 0.2237
    let tile = NSBezierPath(roundedRect: body, xRadius: radius, yRadius: radius)

    let shadow = NSShadow()
    shadow.shadowColor = NSColor.black.withAlphaComponent(0.3)
    shadow.shadowBlurRadius = s * 0.028
    shadow.shadowOffset = NSSize(width: 0, height: -s * 0.012)
    NSGraphicsContext.saveGraphicsState()
    shadow.set()
    color(0x15173A).setFill()
    tile.fill()
    NSGraphicsContext.restoreGraphicsState()

    NSGraphicsContext.saveGraphicsState()
    tile.addClip()
    // Deep blue to violet, lit from the top left.
    NSGradient(colors: [color(0x3B4BD8), color(0x4A2FA8), color(0x1E1650)])!
        .draw(in: tile, angle: -70)
    NSGradient(colors: [color(0x7FD1FF, 0.45), color(0x7FD1FF, 0)])!
        .draw(fromCenter: NSPoint(x: body.minX + body.width * 0.22, y: body.maxY - body.height * 0.18), radius: 0,
              toCenter: NSPoint(x: body.minX + body.width * 0.22, y: body.maxY - body.height * 0.18),
              radius: body.width * 0.75, options: [])
    // A glassy sheen on the upper half.
    NSGradient(colors: [NSColor.white.withAlphaComponent(0.16), NSColor.white.withAlphaComponent(0)])!
        .draw(in: NSRect(x: body.minX, y: body.midY, width: body.width, height: body.height / 2), angle: -90)

    // The graph is described with time going up (0…1 in the body) and drawn with time going left to right.
    func point(_ x: CGFloat, _ y: CGFloat) -> NSPoint {
        NSPoint(x: body.minX + body.width * y, y: body.minY + body.height * (1 - x))
    }
    let line = body.width * 0.058
    let mainX: CGFloat = 0.5

    // A branch merged back on the left, and one still open on the right, as an agent's work in progress.
    let merged = NSBezierPath()
    merged.move(to: point(mainX, 0.26))
    merged.curve(to: point(0.27, 0.42), controlPoint1: point(mainX, 0.35), controlPoint2: point(0.27, 0.32))
    merged.line(to: point(0.27, 0.48))
    merged.curve(to: point(mainX, 0.66), controlPoint1: point(0.27, 0.58), controlPoint2: point(mainX, 0.56))
    let open = NSBezierPath()
    open.move(to: point(mainX, 0.40))
    open.curve(to: point(0.73, 0.58), controlPoint1: point(mainX, 0.50), controlPoint2: point(0.73, 0.47))
    open.line(to: point(0.73, 0.76))
    for path in [merged, open] {
        path.lineWidth = line
        path.lineCapStyle = .round
        path.lineJoinStyle = .round
    }
    let main = NSBezierPath()
    main.move(to: point(mainX, 0.18))
    main.line(to: point(mainX, 0.82))
    main.lineWidth = line
    main.lineCapStyle = .round

    // A soft glow under the lines.
    let glow = NSShadow()
    glow.shadowColor = color(0x9FE3FF, 0.5)
    glow.shadowBlurRadius = s * 0.028
    glow.shadowOffset = .zero
    NSGraphicsContext.saveGraphicsState()
    glow.set()
    color(0xB9A8FF).setStroke()
    merged.stroke()
    color(0x8FE0FF).setStroke()
    open.stroke()
    NSColor.white.setStroke()
    main.stroke()
    NSGraphicsContext.restoreGraphicsState()

    func node(_ x: CGFloat, _ y: CGFloat, radius r: CGFloat, fill: NSColor, ring: NSColor) {
        let center = point(x, y)
        let outer = NSBezierPath(ovalIn: NSRect(x: center.x - body.width * r, y: center.y - body.width * r,
                                                width: body.width * r * 2, height: body.width * r * 2))
        ring.setFill()
        outer.fill()
        let innerRadius = r * 0.52
        let inner = NSBezierPath(ovalIn: NSRect(x: center.x - body.width * innerRadius, y: center.y - body.width * innerRadius,
                                                width: body.width * innerRadius * 2, height: body.width * innerRadius * 2))
        fill.setFill()
        inner.fill()
    }
    let hole = color(0x2B2A86)
    node(mainX, 0.18, radius: 0.07, fill: hole, ring: .white)
    node(0.27, 0.45, radius: 0.062, fill: hole, ring: color(0xB9A8FF))
    node(0.73, 0.76, radius: 0.07, fill: hole, ring: color(0x8FE0FF))
    // The newest commit, a merge, in green: integrated and ready.
    node(mainX, 0.82, radius: 0.085, fill: color(0x3FD07A), ring: .white)

    // A fine light edge, as on glass.
    NSColor.white.withAlphaComponent(0.22).setStroke()
    let edge = NSBezierPath(roundedRect: body.insetBy(dx: s * 0.003, dy: s * 0.003), xRadius: radius, yRadius: radius)
    edge.lineWidth = max(1, s * 0.004)
    edge.stroke()
    NSGraphicsContext.restoreGraphicsState()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

for base in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let name = scale == 1 ? "icon_\(base)x\(base).png" : "icon_\(base)x\(base)@2x.png"
        try render(size: base * scale).write(to: output.appending(path: name))
    }
}

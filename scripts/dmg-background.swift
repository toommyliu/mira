import AppKit

let window = CGSize(width: 640, height: 400)
let canvas = CGSize(width: 1200, height: 900)
let iconY: CGFloat = 180
let miraX: CGFloat = 190
let applicationsX: CGFloat = 450
let ink: UInt32 = 0x18181b
let space = CGColorSpace(name: CGColorSpace.sRGB)!

func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        srgbRed: CGFloat(hex >> 16 & 255) / 255,
        green: CGFloat(hex >> 8 & 255) / 255,
        blue: CGFloat(hex & 255) / 255,
        alpha: alpha
    )
}

func glow(_ context: CGContext, at center: CGPoint, radius: CGSize, _ color: CGColor) {
    let gradient = CGGradient(
        colorsSpace: space, colors: [color, color.copy(alpha: 0)!] as CFArray, locations: [0, 1])!
    context.saveGState()
    context.translateBy(x: center.x, y: center.y)
    context.scaleBy(x: 1, y: radius.height / radius.width)
    context.drawRadialGradient(
        gradient, startCenter: .zero, startRadius: 0, endCenter: .zero, endRadius: radius.width, options: [])
    context.restoreGState()
}

func arrow(_ context: CGContext, from start: CGPoint, via apex: CGPoint, to end: CGPoint) {
    let length = hypot(end.x - apex.x, end.y - apex.y)
    let direction = CGPoint(x: (end.x - apex.x) / length, y: (end.y - apex.y) / length)
    func wing(_ angle: CGFloat) -> CGPoint {
        CGPoint(
            x: end.x - 6.5 * (direction.x * cos(angle) - direction.y * sin(angle)),
            y: end.y - 6.5 * (direction.y * cos(angle) + direction.x * sin(angle)))
    }
    context.saveGState()
    context.move(to: start)
    context.addQuadCurve(to: end, control: apex)
    context.move(to: wing(0.62))
    context.addLine(to: end)
    context.addLine(to: wing(-0.62))
    context.setLineWidth(1.5)
    context.setLineCap(.round)
    context.setLineJoin(.round)
    context.replacePathWithStrokedPath()
    context.clip()
    let fade = CGGradient(
        colorsSpace: space, colors: [color(ink, 0.04), color(ink, 0.21), color(ink, 0.5)] as CFArray,
        locations: [0, 0.5, 1])!
    context.drawLinearGradient(
        fade, start: CGPoint(x: start.x, y: 0), end: CGPoint(x: end.x, y: 0),
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    context.restoreGState()
}

func sparkle(_ context: CGContext, at center: CGPoint, size: CGFloat, _ color: CGColor) {
    let waist = size * 0.22
    context.move(to: CGPoint(x: center.x, y: center.y - size))
    context.addQuadCurve(to: CGPoint(x: center.x + size, y: center.y), control: CGPoint(x: center.x + waist, y: center.y - waist))
    context.addQuadCurve(to: CGPoint(x: center.x, y: center.y + size), control: CGPoint(x: center.x + waist, y: center.y + waist))
    context.addQuadCurve(to: CGPoint(x: center.x - size, y: center.y), control: CGPoint(x: center.x - waist, y: center.y + waist))
    context.addQuadCurve(to: CGPoint(x: center.x, y: center.y - size), control: CGPoint(x: center.x - waist, y: center.y - waist))
    context.setFillColor(color)
    context.fillPath()
}

func text(_ string: String, centerY: CGFloat, font: NSFont, alpha: CGFloat) {
    let paragraph = NSMutableParagraphStyle()
    paragraph.alignment = .center
    let height = font.ascender - font.descender
    NSAttributedString(
        string: string,
        attributes: [
            .font: font,
            .foregroundColor: NSColor(cgColor: color(ink, alpha))!,
            .paragraphStyle: paragraph,
        ]
    ).draw(in: CGRect(x: 0, y: centerY - height / 2, width: window.width, height: height + 2))
}

func render(scale: CGFloat) -> Data {
    let context = CGContext(
        data: nil, width: Int(canvas.width * scale), height: Int(canvas.height * scale),
        bitsPerComponent: 8, bytesPerRow: 0, space: space,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.translateBy(x: 0, y: canvas.height * scale)
    context.scaleBy(x: scale, y: -scale)

    context.setFillColor(color(0xe8e6e0))
    context.fill(CGRect(origin: .zero, size: canvas))
    glow(context, at: CGPoint(x: window.width / 2, y: 170), radius: CGSize(width: 470, height: 330), color(0xf6f5f1))
    glow(context, at: CGPoint(x: miraX, y: iconY + 57), radius: CGSize(width: 46, height: 6), color(ink, 0.2))
    glow(context, at: CGPoint(x: applicationsX, y: iconY + 57), radius: CGSize(width: 54, height: 6), color(ink, 0.2))

    let apex = CGPoint(x: (miraX + applicationsX) / 2, y: iconY - 74)
    arrow(
        context,
        from: CGPoint(x: miraX + 76, y: iconY - 14),
        via: apex,
        to: CGPoint(x: applicationsX - 80, y: iconY - 14))
    let violet: UInt32 = 0x8f7cf0
    let star = CGPoint(x: apex.x + 32, y: apex.y + 6)
    glow(context, at: star, radius: CGSize(width: 11, height: 11), color(violet, 0.1))
    sparkle(context, at: star, size: 5, color(violet, 0.75))
    sparkle(context, at: CGPoint(x: apex.x - 30, y: apex.y + 14), size: 3, color(0xe9976f, 0.7))
    context.setFillColor(color(violet, 0.35))
    context.fillEllipse(in: CGRect(x: apex.x + 7, y: apex.y - 9, width: 2.4, height: 2.4))

    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
    text("Drag Mira into Applications", centerY: window.height - 64, font: .systemFont(ofSize: 13, weight: .medium), alpha: 0.62)
    NSGraphicsContext.restoreGraphicsState()

    let image = NSBitmapImageRep(cgImage: context.makeImage()!)
    image.size = canvas
    return image.representation(using: .png, properties: [:])!
}

let directory = URL(fileURLWithPath: CommandLine.arguments[1])
try render(scale: 1).write(to: directory.appendingPathComponent("background.png"))
try render(scale: 2).write(to: directory.appendingPathComponent("background@2x.png"))

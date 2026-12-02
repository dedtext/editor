// icon-layers.swift FONT ASSETS WORD
//
// Draws the SVG layers of the app's icon into the Assets folder of its Icon Composer document.
// Each layer covers the 1024-point canvas, which the system masks to the icon's rounded square.
// The icon is a sheet of paper that fills the canvas, and sheet.svg's first path is its outline.
// The prompt line ends in WORD, which is set in FONT and turned to outlines because Icon Composer draws no text.
import CoreGraphics
import CoreText
import Foundation

let arguments = CommandLine.arguments
guard arguments.count == 4 else {
  FileHandle.standardError.write("usage: icon-layers.swift FONT ASSETS WORD\n".data(using: .utf8)!)
  exit(2)
}
let fontURL = URL(fileURLWithPath: arguments[1])
let assets = URL(fileURLWithPath: arguments[2])
let word = arguments[3]

/// The system's mask is a square whose corners are smoothed with this radius and smoothing, which fits it to a
/// fraction of a pixel at 1024 points.
let maskCorner = (radius: CGFloat(266), smoothing: CGFloat(0.65))

/// A number for SVG, with at most two decimals and no trailing zeros.
func number(_ value: CGFloat) -> String {
  var text = String(format: "%.2f", Double(value))
  while text.hasSuffix("0") { text.removeLast() }
  if text.hasSuffix(".") { text.removeLast() }
  return text == "-0" ? "0" : text
}

func svgPath(_ path: CGPath) -> String {
  var data = ""
  path.applyWithBlock { element in
    let p = element.pointee.points
    switch element.pointee.type {
    case .moveToPoint: data += "M\(number(p[0].x)) \(number(p[0].y))"
    case .addLineToPoint: data += "L\(number(p[0].x)) \(number(p[0].y))"
    case .addQuadCurveToPoint:
      data += "Q\(number(p[0].x)) \(number(p[0].y)) \(number(p[1].x)) \(number(p[1].y))"
    case .addCurveToPoint:
      data += "C\(number(p[0].x)) \(number(p[0].y)) \(number(p[1].x)) \(number(p[1].y)) "
      data += "\(number(p[2].x)) \(number(p[2].y))"
    case .closeSubpath: data += "Z"
    @unknown default: break
    }
  }
  return data
}

func gradient(_ id: String, _ from: CGPoint, _ to: CGPoint, _ stops: [(CGFloat, String)]) -> String {
  let colors = stops.map { "<stop offset=\"\(number($0.0))\" stop-color=\"\($0.1)\"/>" }.joined()
  return "<linearGradient id=\"\(id)\" x1=\"\(number(from.x))\" y1=\"\(number(from.y))\" x2=\"\(number(to.x))\" "
    + "y2=\"\(number(to.y))\" gradientUnits=\"userSpaceOnUse\">\(colors)</linearGradient>"
}

/// The attributes of a filter's region, which is `box` grown by `margin` and further by `below`.
///
/// The region is in whole points, so that its edges lie on pixels at the canvas's size.
func region(_ box: CGRect, _ margin: CGFloat, below: CGFloat = 0) -> String {
  let (left, top) = ((box.minX - margin).rounded(.down), (box.minY - margin).rounded(.down))
  let (right, bottom) = ((box.maxX + margin).rounded(.up), (box.maxY + margin + below).rounded(.up))
  return "filterUnits=\"userSpaceOnUse\" x=\"\(number(left))\" y=\"\(number(top))\" "
    + "width=\"\(number(right - left))\" height=\"\(number(bottom - top))\" color-interpolation-filters=\"sRGB\""
}

/// The filters for the part in `box`, which draw its drop shadow and the shade and light at its edges.
///
/// The light comes from the upper left, so the light lies along each edge that faces it and the shade along the rest.
/// Each is a soft band and a thin crisp line at the very edge, as icon-cute.swift draws them for Cute.icon.
/// The bevel scales how strong both are.
///
/// Each region is only as large as its effect needs, because a filter costs in proportion to the pixels of its region.
/// The shadow reaches three of its deviations past the part, and lower by the lift. The shade and light lie inside the
/// part, but their blurred copies are moved by up to the lift, so the margin keeps what moves in from past the edge.
func clayFilters(_ name: String, box: CGRect, blur: CGFloat, lift: CGFloat, bevel: CGFloat = 1) -> String {
  let dropBox = region(box, (3 * blur * 1.4).rounded(.up) + 1, below: lift)
  let edgeBox = region(box, lift.rounded(.up) + 2)
  // The light falls mostly from above and a little from the left.
  let (across, down): (CGFloat, CGFloat) = (0.5, 0.866)
  // The part less a copy of itself that is blurred and moved away from the light is a band inside each edge that faces
  // the light, and moving the copy toward the light gives the band inside each edge that faces away.
  func band(_ tag: String, _ spread: CGFloat, _ shift: CGFloat, _ sign: CGFloat, _ color: String, _ opacity: CGFloat)
    -> String
  {
    "<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"\(number(spread))\" result=\"\(tag)b\"/>"
      + "<feOffset in=\"\(tag)b\" dx=\"\(number(sign * shift * across))\" dy=\"\(number(sign * shift * down))\" "
      + "result=\"\(tag)o\"/><feComposite in=\"SourceAlpha\" in2=\"\(tag)o\" operator=\"arithmetic\" k2=\"1\" k3=\"-1\" "
      + "result=\"\(tag)e\"/><feFlood flood-color=\"\(color)\" flood-opacity=\"\(number(opacity))\"/>"
      + "<feComposite in2=\"\(tag)e\" operator=\"in\" result=\"\(tag)\"/>"
  }
  // CoreSVG ignores <feMerge>, so an arithmetic composite adds the soft band and the crisp line.
  func edge(_ sign: CGFloat, _ color: String, _ soft: CGFloat, _ crisp: CGFloat) -> String {
    band("s", blur, lift * (sign > 0 ? 0.7 : 1), sign, color, soft)
      + band("c", max(1, blur * 0.12), max(1.5, lift * 0.18), sign, color, crisp)
      + "<feComposite in=\"s\" in2=\"c\" operator=\"arithmetic\" k2=\"1\" k3=\"1\"/>"
  }
  return "<filter id=\"\(name)-drop\" \(dropBox)><feGaussianBlur stdDeviation=\"\(number(blur * 1.4))\"/>"
    + "<feOffset dy=\"\(number(lift))\"/></filter>"
    + "<filter id=\"\(name)-shade\" \(edgeBox)>\(edge(-1, "#24262b", 0.42 * bevel, 0.4 * bevel))</filter>"
    + "<filter id=\"\(name)-light\" \(edgeBox)>\(edge(1, "#ffffff", 0.32 * bevel, 0.7 * bevel))</filter>"
}

/// A part drawn as matte clay, which is its drop shadow, its fill, and then the shade and light at its edges.
///
/// CoreSVG draws a filter only when it has one output, so each effect is a copy of the part with a filter of its own.
/// The shape gives the part's element with the attributes that paint it.
func clay(_ name: String, _ fill: String, drop: CGFloat = 0.5, _ shape: (String) -> String) -> String {
  [
    shape("fill=\"#000\" opacity=\"\(number(drop))\" filter=\"url(#\(name)-drop)\""),
    shape("fill=\"\(fill)\""),
    shape("fill=\"#000\" filter=\"url(#\(name)-shade)\""),
    shape("fill=\"#000\" filter=\"url(#\(name)-light)\""),
  ].joined(separator: "\n")
}

func write(_ name: String, _ body: String) {
  let svg = """
    <svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
    \(body)
    </svg>

    """
  do {
    try svg.write(to: assets.appendingPathComponent(name), atomically: true, encoding: .utf8)
  } catch {
    FileHandle.standardError.write("icon-layers: \(name): \(error)\n".data(using: .utf8)!)
    exit(1)
  }
}

/// The cubic curves of a smoothed right-angled corner, after figma-squircle.
///
/// The corner is at the origin, the edge before it runs along +x into it, and the edge after it runs along +y away.
func smoothCorner(_ radius: CGFloat, _ smoothing: CGFloat) -> (start: CGPoint, curves: [(CGPoint, CGPoint, CGPoint)]) {
  let radians = { (degrees: CGFloat) in degrees * .pi / 180 }
  let p = (1 + smoothing) * radius
  let arcDegrees = 90 * (1 - smoothing)
  let arcLength = sin(radians(arcDegrees / 2)) * radius * sqrt(2)
  let alpha = (90 - arcDegrees) / 2
  let beta = 45 * smoothing
  let c = radius * tan(radians(alpha / 2)) * cos(radians(beta))
  let d = c * tan(radians(beta))
  let b = (p - arcLength - c - d) / 3
  let a = 2 * b
  let arcStart = CGPoint(x: -p + a + b + c, y: d)
  let arcEnd = CGPoint(x: arcStart.x + arcLength, y: arcStart.y + arcLength)
  var curves = [(CGPoint(x: -p + a, y: 0), CGPoint(x: -p + a + b, y: 0), arcStart)]
  // The circular arc about (-radius, radius) between the two smoothed ends is one cubic.
  let center = CGPoint(x: -radius, y: radius)
  let handle = 4 / 3 * tan(radians(arcDegrees) / 4) * radius
  func tangent(_ q: CGPoint) -> CGPoint {
    let r = CGPoint(x: q.x - center.x, y: q.y - center.y)
    let length = sqrt(r.x * r.x + r.y * r.y)
    return CGPoint(x: -r.y / length, y: r.x / length)
  }
  let (t1, t2) = (tangent(arcStart), tangent(arcEnd))
  curves.append(
    (
      CGPoint(x: arcStart.x + handle * t1.x, y: arcStart.y + handle * t1.y),
      CGPoint(x: arcEnd.x - handle * t2.x, y: arcEnd.y - handle * t2.y), arcEnd
    ))
  curves.append(
    (CGPoint(x: arcEnd.x + d, y: arcEnd.y + c), CGPoint(x: arcEnd.x + d, y: arcEnd.y + b + c), CGPoint(x: 0, y: p)))
  return (CGPoint(x: -p, y: 0), curves)
}

/// A clockwise polygon whose corners are rounded by their own radius and smoothing.
///
/// Only a right angle can be smoothed, so any other corner, or a smoothing of zero, is a circular arc.
func roundedPolygon(_ points: [CGPoint], _ corners: [(radius: CGFloat, smoothing: CGFloat)]) -> CGPath {
  let path = CGMutablePath()
  let n = points.count
  func unit(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
    let (dx, dy) = (b.x - a.x, b.y - a.y)
    let length = sqrt(dx * dx + dy * dy)
    return CGPoint(x: dx / length, y: dy / length)
  }
  for i in 0..<n {
    let vertex = points[i], previous = points[(i + n - 1) % n], next = points[(i + 1) % n]
    let (u, w) = (unit(previous, vertex), unit(vertex, next))
    let (radius, smoothing) = corners[i]
    let cosine = u.x * w.x + u.y * w.y
    if abs(cosine) < 1e-6 && smoothing > 0 {
      let local = { (q: CGPoint) in CGPoint(x: vertex.x + q.x * u.x + q.y * w.x, y: vertex.y + q.x * u.y + q.y * w.y) }
      let (start, curves) = smoothCorner(radius, smoothing)
      if i == 0 { path.move(to: local(start)) } else { path.addLine(to: local(start)) }
      for (c1, c2, end) in curves { path.addCurve(to: local(end), control1: local(c1), control2: local(c2)) }
    } else {
      let reach = radius / tan(acos(max(-1, min(1, -cosine))) / 2)
      let start = CGPoint(x: vertex.x - u.x * reach, y: vertex.y - u.y * reach)
      if i == 0 { path.move(to: start) } else { path.addLine(to: start) }
      path.addArc(tangent1End: vertex, tangent2End: next, radius: radius)
    }
  }
  path.closeSubpath()
  return path
}

// The sheet fills the canvas, so its outline is the mask's own except where the fold cuts its top right corner.
// The rest of the layout was measured in pixels on a mockup whose sheet spans 209 pixels from (51, 57).
// `sheetScale` maps those pixels to points on the sheet.
let (left, top, right, bottom): (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 1024, 1024)
let sheetScale: CGFloat = 1024 / 209

// The contents shrink about the sheet's middle to `contents` of their size in the mockup, which widens their margin.
// `x`, `y` and `scale` map the mockup's pixels to the points of the contents.
let contents: CGFloat = 0.9
let scale = sheetScale * contents
let x = { (pixel: CGFloat) in 512 + ((pixel - 51) * sheetScale - 512) * contents }
let y = { (pixel: CGFloat) in 512 + ((pixel - 57) * sheetScale - 512) * contents }

// The sheet's corner at the foot of the cut is rounded broadly, so that the paper curves out from under the fold.
let cut = 65 * sheetScale, cutTop = 3 * sheetScale, cutCorner = 8.5 * sheetScale
let sheet = roundedPolygon(
  [
    CGPoint(x: left, y: top), CGPoint(x: right - cut, y: top), CGPoint(x: right, y: top + cut),
    CGPoint(x: right, y: bottom), CGPoint(x: left, y: bottom),
  ],
  [maskCorner, (cutTop, 0), (cutCorner, 0), maskCorner, maskCorner])
let sheetLight = gradient(
  "g", CGPoint(x: left, y: top), CGPoint(x: right, y: bottom), [(0, "#464a52"), (0.4, "#1f2125"), (1, "#0b0c0e")])
// The sheet is lit as clay too, so that its top and left edges catch the light and its right edge stays quiet.
// Its first path is its outline, which icon-dock.swift reads, and the system's group shadow lifts it.
let sheetOutline = svgPath(sheet)
write(
  "sheet.svg",
  "<defs>\(sheetLight)\(clayFilters("s", box: sheet.boundingBoxOfPath, blur: 12, lift: 14, bevel: 0.6))</defs>\n"
    + "<path d=\"\(sheetOutline)\" fill=\"url(#g)\"/>\n"
    + "<path d=\"\(sheetOutline)\" fill=\"#000\" filter=\"url(#s-shade)\"/>\n"
    + "<path d=\"\(sheetOutline)\" fill=\"#000\" filter=\"url(#s-light)\"/>")

// The folded corner lies along the cut's edge, from the top of the sheet to where the sheet's lower corner leaves it.
// Its top corner turns at 45 degrees where the sheet's turns at 135, so its radius is smaller by tan²(22.5°), and the
// two leave the cut's edge at the same point.
// Its tip is sharp and stops where the sheet starts to curve away, so that the paper curves out from under the fold.
// The crease's corner is rounded broadly, as paper that is folded back rather than creased flat.
// The flap is matte clay that casts a soft shadow on the sheet, so that it reads as paper and not as a plate of glass.
let fold = right - cut, flap = cut - cutCorner * tan(.pi / 8) / sqrt(2)
let flapPath = roundedPolygon(
  [CGPoint(x: fold, y: top), CGPoint(x: fold + flap, y: top + flap), CGPoint(x: fold, y: top + flap)],
  [(cutTop * pow(tan(.pi / 8), 2), 0), (2, 0), (16 * sheetScale, 0)])
let flapLight = gradient(
  "g", CGPoint(x: fold, y: top), CGPoint(x: fold + flap * 0.8, y: top + flap), [(0, "#8d9098"), (1, "#56595f")])
write(
  "fold.svg",
  "<defs>\(flapLight)\(clayFilters("f", box: flapPath.boundingBoxOfPath, blur: 9, lift: 10, bevel: 0.3))</defs>\n"
    + clay("f", "url(#g)", drop: 0.55) { "<path d=\"\(svgPath(flapPath))\" \($0)/>" })

// The type is drawn as clay, but flatter than Cute.icon's parts, so its bevel and shadows are about half as strong.
let typeBevel: CGFloat = 0.5, typeDrop: CGFloat = 0.3

// The lines of text, each lit from its left end and drawn as clay.
let barLeft = x(73), barHeight = 15.5 * scale
let bars: [(center: CGFloat, length: CGFloat, from: String, to: String)] = [
  (113.5, 89, "#8fa4c1", "#5d6a7e"), (143.5, 75.5, "#777b85", "#51545c"), (174.5, 54, "#64676f", "#4d4f56"),
]
let barLights = bars.enumerated().map { i, bar in
  gradient("g\(i)", CGPoint(x: barLeft, y: 0), CGPoint(x: barLeft + bar.length * scale, y: 0), [(0, bar.from), (1, bar.to)])
}
let barBoxes = bars.map { bar in
  CGRect(x: barLeft, y: y(bar.center) - barHeight / 2, width: bar.length * scale, height: barHeight)
}
let barFilters = barBoxes.enumerated().map { i, box in
  clayFilters("l\(i)", box: box, blur: 5, lift: 6, bevel: typeBevel)
}
write(
  "lines.svg",
  "<defs>\(barLights.joined())\(barFilters.joined())</defs>\n"
    + barBoxes.enumerated().map { i, box in
      clay("l\(i)", "url(#g\(i))", drop: typeDrop) { paint in
        "<rect x=\"\(number(box.minX))\" y=\"\(number(box.minY))\" width=\"\(number(box.width))\" "
          + "height=\"\(number(box.height))\" rx=\"\(number(barHeight / 2))\" \(paint)/>"
      }
    }.joined(separator: "\n"))

/// The outline of a chevron that a stroke of width 2 * half with round ends would draw from end to tip to end.
///
/// Its tip is rounded by `tip` outside and by `inner` inside, which is tighter than a round join, as in a font's glyph.
func chevronOutline(_ ends: (CGPoint, CGPoint), _ tip: CGPoint, half: CGFloat, tipRadius: CGFloat, inner: CGFloat)
  -> CGPath
{
  func unit(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
    let length = hypot(b.x - a.x, b.y - a.y)
    return CGPoint(x: (b.x - a.x) / length, y: (b.y - a.y) / length)
  }
  func meet(_ a: CGPoint, _ da: CGPoint, _ b: CGPoint, _ db: CGPoint) -> CGPoint {
    let k = ((b.x - a.x) * db.y - (b.y - a.y) * db.x) / (da.x * db.y - da.y * db.x)
    return CGPoint(x: a.x + da.x * k, y: a.y + da.y * k)
  }
  let (e1, e2) = ends
  let (d1, d2) = (unit(e1, tip), unit(e2, tip))
  // Each normal points away from the other arm, which is the outside of the chevron.
  let (n1, n2) = (CGPoint(x: d1.y, y: -d1.x), CGPoint(x: -d2.y, y: d2.x))
  let side = { (e: CGPoint, n: CGPoint, s: CGFloat) in CGPoint(x: e.x + s * n.x * half, y: e.y + s * n.y * half) }
  // A square end whose two corners are rounded by half is the round end of the stroke.
  let end = { (e: CGPoint, d: CGPoint, n: CGPoint, s: CGFloat) in
    CGPoint(x: e.x - d.x * half + s * n.x * half, y: e.y - d.y * half + s * n.y * half)
  }
  let points = [
    end(e1, d1, n1, 1), meet(side(e1, n1, 1), d1, side(e2, n2, 1), d2), end(e2, d2, n2, 1), end(e2, d2, n2, -1),
    meet(side(e1, n1, -1), d1, side(e2, n2, -1), d2), end(e1, d1, n1, -1),
  ]
  return roundedPolygon(points, [(half, 0), (tipRadius, 0), (half, 0), (half, 0), (inner, 0), (half, 0)])
}

// The prompt is the glyph of Cute.icon's prompt, at a weight that stands beside the word.
// Its round ends line up with the left ends of the lines, and its middle is where the mockup's prompt had its tip.
let promptHalf: CGFloat = 17.5, promptLeft = x(73), promptMiddle = y(214)
let chevronEnd = promptLeft + promptHalf
let chevron = chevronOutline(
  (CGPoint(x: chevronEnd, y: promptMiddle - 51), CGPoint(x: chevronEnd, y: promptMiddle + 51)),
  CGPoint(x: chevronEnd + 56, y: promptMiddle), half: promptHalf, tipRadius: 10, inner: 2)
let underscoreHeight = promptHalf * 25 / 14
let underscore = CGRect(
  x: chevronEnd + 89, y: promptMiddle + 54.5 - underscoreHeight / 2, width: 98, height: underscoreHeight)
let prompt = CGMutablePath()
prompt.addPath(chevron)
prompt.addPath(
  CGPath(roundedRect: underscore, cornerWidth: underscoreHeight / 2, cornerHeight: underscoreHeight / 2, transform: nil))
// One gradient runs across the whole prompt, as it does in Cute.icon.
let promptBox = prompt.boundingBoxOfPath
let promptLight = gradient(
  "c", CGPoint(x: promptBox.minX, y: promptBox.minY), CGPoint(x: promptBox.maxX, y: promptBox.maxY),
  [(0, "#90a6cf"), (1, "#5f6f8d")])
write(
  "prompt.svg",
  "<defs>\(promptLight)\(clayFilters("t", box: promptBox, blur: 4, lift: 5, bevel: typeBevel))</defs>\n"
    + clay("t", "url(#c)", drop: typeDrop) { "<path d=\"\(svgPath(prompt))\" \($0)/>" })

// The word's ascender and width fit those of the mockup's word.
// Inter is narrower than the mockup's face, so the outlines widen a little rather than the letters spreading apart.
guard let descriptors = CTFontManagerCreateFontDescriptorsFromURL(fontURL as CFURL) as? [CTFontDescriptor],
  let face = descriptors.first
else {
  FileHandle.standardError.write("icon-layers: \(fontURL.path) is not a font\n".data(using: .utf8)!)
  exit(1)
}
let weightAxis = 0x7767_6874
let bold = CTFontDescriptorCreateCopyWithAttributes(face, [kCTFontVariationAttribute: [weightAxis: 680]] as CFDictionary)
let tracking: CGFloat = 4
func outline(_ size: CGFloat) -> CGPath {
  let font = CTFontCreateWithFontDescriptor(bold, size, nil)
  let attributes: [NSAttributedString.Key: Any] = [
    kCTFontAttributeName as NSAttributedString.Key: font, kCTKernAttributeName as NSAttributedString.Key: tracking,
  ]
  let line = CTLineCreateWithAttributedString(NSAttributedString(string: word, attributes: attributes))
  let path = CGMutablePath()
  for case let run as CTRun in CTLineGetGlyphRuns(line) as NSArray {
    let count = CTRunGetGlyphCount(run)
    var glyphs = [CGGlyph](repeating: 0, count: count)
    var positions = [CGPoint](repeating: .zero, count: count)
    CTRunGetGlyphs(run, CFRange(location: 0, length: count), &glyphs)
    CTRunGetPositions(run, CFRange(location: 0, length: count), &positions)
    for (glyph, position) in zip(glyphs, positions) {
      guard let shape = CTFontCreatePathForGlyph(font, glyph, nil) else { continue }
      path.addPath(shape, transform: CGAffineTransform(translationX: position.x, y: 0).scaledBy(x: 1, y: -1))
    }
  }
  return path
}
// The word starts at `wordLeft` in the mockup's pixels, a little left of the mockup's word.
// The aligned prompt ends sooner than the mockup's, and this keeps the gap after it from looking loose.
let wordLeft: CGFloat = 140
let ascender = (231 - 195) * scale
let fontSize = 100 * ascender / -outline(100).boundingBoxOfPath.minY
let unplaced = outline(fontSize)
let bounds = unplaced.boundingBoxOfPath
// A word wider than the mockup's shrinks whole, so that it keeps its shape and the sheet's margin.
let fit = 88 * scale / bounds.width
let (sx, sy) = fit < 1 ? (fit, fit) : (min(fit, 1.06), 1)
var placement = CGAffineTransform(translationX: x(wordLeft) - bounds.minX * sx, y: y(231)).scaledBy(x: sx, y: sy)
guard let letters = unplaced.copy(using: &placement) else { exit(1) }
let box = letters.boundingBoxOfPath
let wordLight = gradient(
  "g", CGPoint(x: box.minX, y: box.minY), CGPoint(x: box.maxX, y: box.maxY), [(0, "#d9d8dc"), (1, "#9c9ba1")])
write(
  "word.svg",
  "<defs>\(wordLight)\(clayFilters("t", box: letters.boundingBoxOfPath, blur: 4, lift: 5, bevel: typeBevel))</defs>\n"
    + clay("t", "url(#g)", drop: typeDrop) { "<path d=\"\(svgPath(letters))\" \($0)/>" })

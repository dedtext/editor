// icon-cute.swift ASSETS
//
// Draws the SVG layers of Cute.icon, a skull that peeks over a ledge, into the Assets folder of that document.
// Each layer covers the 1024-point canvas, which the system masks to the icon's rounded square.
// Each part is matte and gets its depth from shadows, as an ordinary macOS icon does, so no layer uses glass.
//
// Icon Composer draws SVG through CoreSVG, which shapes how each effect is built:
//   - it draws a filter only when the filter has one output, because it ignores <feMerge>;
//   - it ignores <feMorphology>, <use> and clip-rule.
// So each effect is a copy of the part's path with a filter of its own, and the copies are stacked in order.
import CoreGraphics
import Foundation

let arguments = CommandLine.arguments
guard arguments.count == 2 else {
  FileHandle.standardError.write("usage: icon-cute.swift ASSETS\n".data(using: .utf8)!)
  exit(2)
}
let assets = URL(fileURLWithPath: arguments[1])

/// A number with one decimal, as every coordinate of a path is written.
func fixed(_ value: CGFloat) -> String {
  String(format: "%.1f", Double(value))
}

/// A number with at most six significant digits and no trailing zeros.
func short(_ value: CGFloat) -> String {
  String(format: "%g", Double(value))
}

/// A whole number without a decimal point, and any other number in the fewest digits that read back as it.
func plain(_ value: CGFloat) -> String {
  value == value.rounded() ? String(Int(value)) : "\(Double(value))"
}

/// The value rounded to the given number of decimals, which rounds the exact binary value as printf does.
func round(_ value: CGFloat, _ decimals: Int) -> CGFloat {
  CGFloat(Double(String(format: "%.\(decimals)f", Double(value)))!)
}

func point(_ p: CGPoint) -> String {
  "\(fixed(p.x)) \(fixed(p.y))"
}

/// A closed path through the points that rounds each corner, convex or concave, with its radius.
func rounded(_ points: [CGPoint], _ radii: [CGFloat]) -> String {
  var corners: [(a: CGPoint, b: CGPoint, radius: CGFloat, sweep: Int)] = []
  for i in points.indices {
    let p0 = points[(i + points.count - 1) % points.count]
    let p1 = points[i]
    let p2 = points[(i + 1) % points.count]
    let r = radii[i]
    let v1 = CGPoint(x: p0.x - p1.x, y: p0.y - p1.y)
    let v2 = CGPoint(x: p2.x - p1.x, y: p2.y - p1.y)
    let (l1, l2) = (hypot(v1.x, v1.y), hypot(v2.x, v2.y))
    let (u1, u2) = (CGPoint(x: v1.x / l1, y: v1.y / l1), CGPoint(x: v2.x / l2, y: v2.y / l2))
    let angle = acos(max(-1, min(1, u1.x * u2.x + u1.y * u2.y)))
    let t = r != 0 ? r / tan(angle / 2) : 0
    let a = CGPoint(x: p1.x + u1.x * t, y: p1.y + u1.y * t)
    let b = CGPoint(x: p1.x + u2.x * t, y: p1.y + u2.y * t)
    let cross = (p1.x - p0.x) * (p2.y - p1.y) - (p1.y - p0.y) * (p2.x - p1.x)
    corners.append((a, b, r, cross > 0 ? 1 : 0))
  }
  var d = "M\(point(corners[0].b))"
  for corner in corners.dropFirst() + corners.prefix(1) {
    d += "L\(point(corner.a))"
    if corner.radius != 0 {
      let r = plain(corner.radius)
      d += "A\(r) \(r) 0 0 \(corner.sweep) \(point(corner.b))"
    }
  }
  return d + "Z"
}

/// The commands that run from the first point to the last and round each corner between them.
///
/// The radii at both ends must be 0, because the path that `rounded` closes is cut open there.
func polyline(_ points: [CGPoint], _ radii: [CGFloat]) -> String {
  let closed = rounded(points, radii).dropFirst().dropLast()
  let body = closed[closed.firstIndex(of: "L")!...].dropFirst()
  return "L" + body[..<body.lastIndex(of: "L")!]
}

func circle(_ c: CGPoint, _ r: CGFloat) -> String {
  "M\(fixed(c.x - r)) \(fixed(c.y))A\(plain(r)) \(plain(r)) 0 1 0 \(fixed(c.x + r)) \(fixed(c.y))"
    + "A\(plain(r)) \(plain(r)) 0 1 0 \(fixed(c.x - r)) \(fixed(c.y))Z"
}

/// A capsule from the end `a`, whose radius is `ra`, to the end `b`, whose radius is `rb`.
func capsule(_ a: CGPoint, _ ra: CGFloat, _ b: CGPoint, _ rb: CGFloat) -> String {
  let (dx, dy) = (b.x - a.x, b.y - a.y)
  let length = hypot(dx, dy)
  let (ux, uy) = (dx / length, dy / length)
  let s = (ra - rb) / length
  let c = sqrt(1 - s * s)
  func side(_ sign: CGFloat) -> (CGPoint, CGPoint) {
    let (ox, oy) = (-uy * sign * c + ux * s, ux * sign * c + uy * s)
    return (CGPoint(x: a.x + ox * ra, y: a.y + oy * ra), CGPoint(x: b.x + ox * rb, y: b.y + oy * rb))
  }
  let ((a1, b1), (a2, b2)) = (side(1), side(-1))
  return "M\(point(a1))L\(point(b1))A\(plain(rb)) \(plain(rb)) 0 0 0 \(point(b2))L\(point(a2))"
    + "A\(plain(ra)) \(plain(ra)) 0 1 0 \(point(a1))Z"
}

/// The outline of a polyline of two segments, as a stroke of width 2 * half with round caps would draw it.
///
/// Its middle corner is rounded by `tip` on the outside and by `inner` on the inside.
/// That is sharper than a round join.
func stroke(_ points: [CGPoint], _ half: CGFloat, _ tip: CGFloat, _ inner: CGFloat) -> String {
  let (e1, t, e2) = (points[0], points[1], points[2])
  func unit(_ v: CGPoint) -> CGPoint { CGPoint(x: v.x / hypot(v.x, v.y), y: v.y / hypot(v.x, v.y)) }
  let d1 = unit(CGPoint(x: t.x - e1.x, y: t.y - e1.y))
  let d2 = unit(CGPoint(x: t.x - e2.x, y: t.y - e2.y))
  // Each normal points away from the other segment, which is the outside of the corner.
  var (n1, n2) = (CGPoint(x: d1.y, y: -d1.x), CGPoint(x: -d2.y, y: d2.x))
  if n1.x * d2.x + n1.y * d2.y < 0 {
    (n1, n2) = (CGPoint(x: -n1.x, y: -n1.y), CGPoint(x: -n2.x, y: -n2.y))
  }
  func meet(_ a: CGPoint, _ da: CGPoint, _ b: CGPoint, _ db: CGPoint) -> CGPoint {
    let det = da.x * db.y - da.y * db.x
    let k = ((b.x - a.x) * db.y - (b.y - a.y) * db.x) / det
    return CGPoint(x: a.x + da.x * k, y: a.y + da.y * k)
  }
  func side(_ e: CGPoint, _ n: CGPoint, _ sign: CGFloat) -> CGPoint {
    CGPoint(x: e.x + sign * n.x * half, y: e.y + sign * n.y * half)
  }
  func end(_ e: CGPoint, _ d: CGPoint, _ n: CGPoint, _ sign: CGFloat) -> CGPoint {
    CGPoint(x: e.x - d.x * half + sign * n.x * half, y: e.y - d.y * half + sign * n.y * half)
  }
  let outer = meet(side(e1, n1, 1), d1, side(e2, n2, 1), d2)
  let innerCorner = meet(side(e1, n1, -1), d1, side(e2, n2, -1), d2)
  let outline = [end(e1, d1, n1, 1), outer, end(e2, d2, n2, 1), end(e2, d2, n2, -1), innerCorner, end(e1, d1, n1, -1)]
  return rounded(outline, [half, tip, half, half, inner, half])
}

/// The edges of a box, which keeps each edge exactly as it was found.
typealias Box = (left: CGFloat, top: CGFloat, right: CGFloat, bottom: CGFloat)

/// The box around the path `d`, which uses only the absolute commands `M`, `L`, `C`, `Q`, `A` and `Z`.
///
/// Its curves and arcs are sampled, which is close enough to size the region of a filter.
func bounds(_ d: String) -> Box {
  let pattern = try! NSRegularExpression(pattern: "[MLCQAZ]|-?[0-9]*\\.?[0-9]+")
  let tokens = pattern.matches(in: d, range: NSRange(d.startIndex..., in: d)).map {
    String(d[Range($0.range, in: d)!])
  }
  var points: [CGPoint] = []
  var (at, start, i) = (CGPoint.zero, CGPoint.zero, 0)
  func take(_ n: Int) -> [CGFloat] { tokens[(i + 1)..<(i + 1 + n)].map { CGFloat(Double($0)!) } }
  while i < tokens.count {
    switch tokens[i] {
    case "M", "L":
      let values = take(2)
      at = CGPoint(x: values[0], y: values[1])
      if tokens[i] == "M" { start = at }
      points.append(at)
      i += 3
    case "C", "Q":
      let n = tokens[i] == "C" ? 6 : 4
      let values = take(n)
      let controls = [at] + stride(from: 0, to: n, by: 2).map { CGPoint(x: values[$0], y: values[$0 + 1]) }
      points += (1...32).map { bezier(controls, CGFloat($0) / 32) }
      at = controls[controls.count - 1]
      i += n + 1
    case "A":
      let values = take(7)
      let end = CGPoint(x: values[5], y: values[6])
      points += arc(at, values[0], values[1], values[3], values[4], end)
      at = end
      i += 8
    default:
      at = start
      i += 1
    }
  }
  let (xs, ys) = (points.map(\.x), points.map(\.y))
  return (xs.min()!, ys.min()!, xs.max()!, ys.max()!)
}

/// The point at `t` on the Bézier curve of the controls, by de Casteljau's construction.
func bezier(_ controls: [CGPoint], _ t: CGFloat) -> CGPoint {
  var controls = controls
  while controls.count > 1 {
    controls = zip(controls, controls.dropFirst()).map { a, b in
      CGPoint(x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t)
    }
  }
  return controls[0]
}

/// Points along the arc from `a` to `b` of the radii `rx` and `ry`, whose axes are not rotated.
///
/// It finds the center as the SVG specification's appendix on arcs does, scaling the radii up where they are too small.
func arc(_ a: CGPoint, _ rx: CGFloat, _ ry: CGFloat, _ large: CGFloat, _ sweep: CGFloat, _ b: CGPoint) -> [CGPoint] {
  let (hx, hy) = ((a.x - b.x) / 2, (a.y - b.y) / 2)
  let scale = max(1.0, sqrt((hx / rx) * (hx / rx) + (hy / ry) * (hy / ry)))
  let (rx, ry) = (rx * scale, ry * scale)
  let num = rx * rx * ry * ry - rx * rx * hy * hy - ry * ry * hx * hx
  var root = sqrt(max(0.0, num / (rx * rx * hy * hy + ry * ry * hx * hx)))
  root = large == sweep ? -root : root
  let (cx, cy) = (root * rx * hy / ry + (a.x + b.x) / 2, -root * ry * hx / rx + (a.y + b.y) / 2)
  let start = atan2((a.y - cy) / ry, (a.x - cx) / rx)
  var sweepAngle = atan2((b.y - cy) / ry, (b.x - cx) / rx) - start
  if sweep != 0 && sweepAngle < 0 {
    sweepAngle += 2 * .pi
  } else if sweep == 0 && sweepAngle > 0 {
    sweepAngle -= 2 * .pi
  }
  return (1...64).map { t in
    let angle = start + sweepAngle * CGFloat(t) / 64
    return CGPoint(x: cx + rx * cos(angle), y: cy + ry * sin(angle))
  }
}

/// The attributes of a filter's region, which is `box` grown by `margin` and further by `below`.
///
/// The region is in whole points, so that its edges lie on pixels at the canvas's size.
func region(_ box: Box, _ margin: CGFloat, below: CGFloat = 0) -> String {
  let (left, top) = (Int((box.left - margin).rounded(.down)), Int((box.top - margin).rounded(.down)))
  let (right, bottom) = (Int((box.right + margin).rounded(.up)), Int((box.bottom + margin + below).rounded(.up)))
  return "filterUnits=\"userSpaceOnUse\" x=\"\(left)\" y=\"\(top)\" width=\"\(right - left)\" "
    + "height=\"\(bottom - top)\" color-interpolation-filters=\"sRGB\""
}

/// The filters for the part in `box`, which draw its shadow and the shade and light at its edges.
///
/// The light comes from the upper left, so the light lies along each edge that faces it and the shade along the rest.
/// Each is a soft band, which the bevel scales, and a thin crisp line at the very edge.
///
/// Each region is only as large as its effect needs, because a filter costs in proportion to the pixels of its region.
/// The shadow reaches three of its deviations past the part, and lower by the lift. The shade and light lie inside the
/// part, but their blurred copies are moved by up to the lift, so the margin keeps what moves in from past the edge.
func filters(_ name: String, _ box: Box, _ blur: CGFloat, _ lift: CGFloat, bevel: CGFloat = 1) -> String {
  let dropBox = region(box, (3 * blur * 1.4).rounded(.up) + 1, below: lift)
  let edgeBox = region(box, lift.rounded(.up) + 2)
  // The light falls mostly from above and a little from the left.
  let (across, down): (CGFloat, CGFloat) = (0.5, 0.866)
  // The part less a copy of itself that is blurred and moved away from the light is a band inside each edge that faces
  // the light, and moving the copy toward the light gives the band inside each edge that faces away.
  func band(_ tag: String, _ spread: CGFloat, _ shift: CGFloat, _ sign: CGFloat, _ color: String, _ opacity: CGFloat)
    -> String
  {
    let (dx, dy) = (round(sign * shift * across, 2), round(sign * shift * down, 2))
    return "<feGaussianBlur in=\"SourceAlpha\" stdDeviation=\"\(short(spread))\" result=\"\(tag)b\"/>"
      + "<feOffset in=\"\(tag)b\" dx=\"\(short(dx))\" dy=\"\(short(dy))\" result=\"\(tag)o\"/>"
      + "<feComposite in=\"SourceAlpha\" in2=\"\(tag)o\" operator=\"arithmetic\" k2=\"1\" k3=\"-1\" "
      + "result=\"\(tag)e\"/>"
      + "<feFlood flood-color=\"\(color)\" flood-opacity=\"\(short(opacity))\"/>"
      + "<feComposite in2=\"\(tag)e\" operator=\"in\" result=\"\(tag)\"/>"
  }
  // CoreSVG ignores <feMerge>, so an arithmetic composite adds the soft band and the crisp line.
  func edge(_ sign: CGFloat, _ color: String, _ soft: CGFloat, _ crisp: CGFloat) -> String {
    band("s", blur, lift * (sign > 0 ? 0.7 : 1), sign, color, soft)
      + band("c", max(1, blur * 0.12), max(1.5, lift * 0.18), sign, color, crisp)
      + "<feComposite in=\"s\" in2=\"c\" operator=\"arithmetic\" k2=\"1\" k3=\"1\"/>"
  }
  return "<filter id=\"\(name)-drop\" \(dropBox)><feGaussianBlur stdDeviation=\"\(short(blur * 1.4))\"/>"
    + "<feOffset dy=\"\(plain(lift))\"/></filter>"
    + "<filter id=\"\(name)-shade\" \(edgeBox)>\(edge(-1, "#37312f", round(0.42 * bevel, 3), 0.4))</filter>"
    + "<filter id=\"\(name)-light\" \(edgeBox)>\(edge(1, "#ffffff", round(0.32 * bevel, 3), 0.7))</filter>"
}

/// A part drawn as matte clay, which is its drop shadow, its fill, and then the shade and light at its edges.
func clay(_ d: String, _ name: String, _ fill: String, drop: CGFloat = 0.5, evenodd: Bool = false) -> String {
  let rule = evenodd ? " fill-rule=\"evenodd\"" : ""
  return [
    "<path\(rule) d=\"\(d)\" fill=\"#000\" opacity=\"\(plain(drop))\" filter=\"url(#\(name)-drop)\"/>",
    "<path\(rule) d=\"\(d)\" fill=\"\(fill)\"/>",
    "<path\(rule) d=\"\(d)\" fill=\"#000\" filter=\"url(#\(name)-shade)\"/>",
    "<path\(rule) d=\"\(d)\" fill=\"#000\" filter=\"url(#\(name)-light)\"/>",
  ].joined(separator: "\n")
}

func write(_ layer: String, _ defs: String, _ body: String) {
  let svg = """
    <svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
    <defs>\(defs)</defs>
    \(body)
    </svg>

    """
  do {
    try svg.write(to: assets.appendingPathComponent("\(layer).svg"), atomically: true, encoding: .utf8)
  } catch {
    FileHandle.standardError.write("icon-cute: \(layer): \(error)\n".data(using: .utf8)!)
    exit(1)
  }
}

// Bone is bright toward the upper left, where the light comes from, and darkens toward the lower right.
let bone =
  "<radialGradient id=\"bone\" cx=\"0.28\" cy=\"0.18\" r=\"1\">"
  + "<stop offset=\"0\" stop-color=\"#f3f0ef\"/><stop offset=\"0.5\" stop-color=\"#e1dcdb\"/>"
  + "<stop offset=\"1\" stop-color=\"#c1bab9\"/></radialGradient>"
// The blue is the slate of the prompt in Editor.icon, so that the two icons share a hue.
let blue =
  "<linearGradient id=\"blue\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">"
  + "<stop offset=\"0\" stop-color=\"#90a6cf\"/><stop offset=\"1\" stop-color=\"#5f6f8d\"/></linearGradient>"

/// The hand at `x`, which is a wide bun with three shallow knuckles of one depth along its lower edge.
///
/// It is widest a little below its middle and rounds in below that, which makes it read as a hand and not a paw.
/// With `grow`, the hand is spread by about that much on each side.
/// That gives the gap that the skull leaves around it.
func paw(_ x: CGFloat, grow: CGFloat = 0) -> String {
  let (sx, sy, middle): (CGFloat, CGFloat, CGFloat) = ((76 + grow) / 76, (51 + grow) / 51, 682)
  func p(_ xy: CGFloat...) -> String {
    stride(from: 0, to: xy.count, by: 2).map {
      "\(fixed(x + xy[$0] * sx)) \(fixed(middle + (xy[$0 + 1] - middle) * sy))"
    }
    .joined(separator: " ")
  }
  return "M\(p(-76, 692))C\(p(-76, 655, -42, 631, 0, 631))C\(p(42, 631, 76, 655, 76, 692))"
    + "C\(p(76, 708, 62, 732, 43, 732))C\(p(35, 732, 29, 730, 25, 727))"
    + "A\(fixed(34 * sx)) \(fixed(34 * sx)) 0 0 1 \(p(-25, 727))"
    + "C\(p(-29, 730, -35, 732, -43, 732))C\(p(-62, 732, -76, 708, -76, 692))Z"
}

/// The short creases that rise from the notches between the knuckles of the hand at `x`.
func creases(_ x: CGFloat) -> String {
  [-25, 25].map { (dx: CGFloat) in
    "M\(short(x + dx)) 727Q\(short(x + dx * 1.02)) 723 \(short(x + dx * 1.04)) 720"
  }.joined()
}

let pawXs: [CGFloat] = [254, 770]

// The sheet is the icon's dark rounded square, lighter at its top.
write(
  "sheet",
  "<linearGradient id=\"g\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1024\" gradientUnits=\"userSpaceOnUse\">"
    + "<stop offset=\"0\" stop-color=\"#2a2c31\"/><stop offset=\"0.3\" stop-color=\"#131417\"/>"
    + "<stop offset=\"1\" stop-color=\"#09090b\"/></linearGradient>",
  "<path d=\"M0 438.9C0 277.36 0 196.59 33.92 136.03C57.89 93.23 93.23 57.89 136.03 33.92C196.59 0 277.36 0 438.9 0"
    + "L585.1 0C746.64 0 827.41 0 887.97 33.92C930.77 57.89 966.11 93.23 990.08 136.03"
    + "C1024 196.59 1024 277.36 1024 438.9"
    + "L1024 585.1C1024 746.64 1024 827.41 990.08 887.97C966.11 930.77 930.77 966.11 887.97 990.08"
    + "C827.41 1024 746.64 1024 585.1 1024L438.9 1024C277.36 1024 196.59 1024 136.03 990.08"
    + "C93.23 966.11 57.89 930.77 33.92 887.97C0 827.41 0 746.64 0 585.1Z\" fill=\"url(#g)\"/>")

// The cranium is a circle that is stretched across by `wide` and cut flat at the cheeks.
// A fillet rounds each of its lower corners, and stretching the cranium leaves the face where it is.
let (cx, cy, radius, cheek, fillet, wide): (CGFloat, CGFloat, CGFloat, CGFloat, CGFloat, CGFloat) =
  (512, 470, 300, 671, 58, 1.045)
let filletX = sqrt((radius - fillet) * (radius - fillet) - (cheek - fillet - cy) * (cheek - fillet - cy)) * wide
func touch(_ side: CGFloat) -> CGPoint {
  CGPoint(
    x: cx + side * filletX * radius / (radius - fillet), y: cy + (cheek - fillet - cy) * radius / (radius - fillet))
}
let (right, left) = (touch(1), touch(-1))
// The jaw is two teeth with flat bottoms and well rounded corners, and the gap between them is flat at its top.
// The teeth hang to 715 whatever the height of the cheeks, and the gap between them starts just below the cheeks.
let jaw = [
  CGPoint(x: cx + filletX, y: cheek), CGPoint(x: 600, y: cheek), CGPoint(x: 600, y: 715), CGPoint(x: 529, y: 715),
  CGPoint(x: 529, y: cheek + 2), CGPoint(x: 495, y: cheek + 2), CGPoint(x: 495, y: 715), CGPoint(x: 424, y: 715),
  CGPoint(x: 424, y: cheek), CGPoint(x: cx - filletX, y: cheek),
]
let jawRadii: [CGFloat] = [0, 13, 23, 21, 12, 12, 21, 23, 13, 0]
let skull =
  "M\(point(left))A\(fixed(radius * wide)) \(plain(radius)) 0 1 1 \(point(right))"
  + "A\(fixed(fillet * wide)) \(plain(fillet)) 0 0 1 \(fixed(cx + filletX)) \(plain(cheek))" + polyline(jaw, jawRadii)
  + "L\(fixed(cx - filletX)) \(plain(cheek))A\(fixed(fillet * wide)) \(plain(fillet)) 0 0 1 \(point(left))Z"
let eyes = circle(CGPoint(x: 357, y: 500), 92) + circle(CGPoint(x: 667, y: 500), 92)
// The nose is a rounded triangle with a nook in its lower edge, like a heart upside down.
// It is drawn with curves because fillets would eat its acute corners.
let nose =
  "M512 538C519 538 524 541 528 548L546 576C552 586 556 596 553 605C550 613 542 616 535 616"
  + "C525 616 517 610 512 600C507 610 499 616 489 616C482 616 474 613 471 605"
  + "C468 596 472 586 478 576L496 548C500 541 505 538 512 538Z"
// The skull is cut away around each paw, so that a gap of the background parts them.
// The outer square winds against the paws, which makes them holes without clip-rule.
let gap: CGFloat = 20
let aroundPaws =
  "<clipPath id=\"around-paws\"><path d=\"M-50 -50V1074H1074V-50Z"
  + pawXs.map { paw($0, grow: gap) }.joined() + "\"/></clipPath>"
write(
  "skull", bone + aroundPaws + filters("s", bounds(skull), 10, 12, bevel: 0.6),
  "<g clip-path=\"url(#around-paws)\">\n"
    + clay(skull + eyes + nose, "s", "url(#bone)", drop: 0.55, evenodd: true) + "\n</g>")

// A hand is lit toward its upper left and darkens toward every edge, most toward the lower right, so it looks puffy.
func puffy(_ id: String, _ x: CGFloat) -> String {
  "<radialGradient id=\"\(id)\" cx=\"\(plain(x - 24))\" cy=\"652\" r=\"106\" gradientUnits=\"userSpaceOnUse\">"
    + "<stop offset=\"0\" stop-color=\"#f3f0ef\"/><stop offset=\"0.55\" stop-color=\"#e1dcdb\"/>"
    + "<stop offset=\"1\" stop-color=\"#bcb5b4\"/></radialGradient>"
}
write(
  "paws",
  puffy("l", pawXs[0]) + puffy("r", pawXs[1])
    + pawXs.map { filters("p\(plain($0))", bounds(paw($0)), 7, 9, bevel: 0.6) }.joined(),
  clay(paw(pawXs[0]), "p\(plain(pawXs[0]))", "url(#l)", drop: 0.6) + "\n"
    + clay(paw(pawXs[1]), "p\(plain(pawXs[1]))", "url(#r)", drop: 0.6)
    + "\n<path d=\"\(pawXs.map(creases).joined())\" fill=\"none\" stroke=\"#a19997\" "
    + "stroke-width=\"3\" stroke-linecap=\"round\" opacity=\"0.35\"/>")

// The marks are two capsules beside the skull, each a little wider at its outer end.
let marks =
  capsule(CGPoint(x: 821, y: 135), 22, CGPoint(x: 779, y: 211), 19)
  + capsule(CGPoint(x: 902, y: 225), 22, CGPoint(x: 826, y: 265), 19)
write("spark", blue + filters("m", bounds(marks), 4, 5), clay(marks, "m", "url(#blue)"))

// The prompt is set like a monospace glyph, a chevron and an underscore level with its foot.
// The chevron is an outline because CoreSVG smears the shadow of a stroke.
let chevron = stroke([CGPoint(x: 431, y: 801), CGPoint(x: 487, y: 852), CGPoint(x: 431, y: 903)], 14, 10, 2)
let underscore = rounded(
  [CGPoint(x: 520, y: 894), CGPoint(x: 618, y: 894), CGPoint(x: 618, y: 919), CGPoint(x: 520, y: 919)],
  [12.5, 12.5, 12.5, 12.5])
write(
  "prompt", blue + filters("t", bounds(chevron + underscore), 4, 5), clay(chevron + underscore, "t", "url(#blue)"))

// The ledge is a dark shelf across the foot of the icon, lit along its top edge.
let ledge = "M0 1024L0 736Q0 696 40 696L984 696Q1024 696 1024 736L1024 1024Z"
write(
  "ledge",
  "<linearGradient id=\"g\" x1=\"0\" y1=\"696\" x2=\"0\" y2=\"1024\" gradientUnits=\"userSpaceOnUse\">"
    + "<stop offset=\"0\" stop-color=\"#232529\"/><stop offset=\"0.5\" stop-color=\"#17181b\"/>"
    + "<stop offset=\"1\" stop-color=\"#0e0f11\"/></linearGradient>" + filters("l", bounds(ledge), 3, 4),
  "<path d=\"\(ledge)\" fill=\"#000\" opacity=\"0.6\" filter=\"url(#l-drop)\"/>\n"
    + "<path d=\"\(ledge)\" fill=\"url(#g)\"/>\n"
    + "<path d=\"\(ledge)\" fill=\"#000\" filter=\"url(#l-light)\"/>")

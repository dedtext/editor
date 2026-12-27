// icon-dock.swift BODY SHEET OUT SIZE
//
// Puts BODY, a render of the icon that fills its square, on the macOS grid as the image that the app gives the Dock.
// The Dock draws that image as it is, so this does what the system does to an icon in a bundle:
//   - it cuts BODY to the outline of the sheet, which is the first path of SHEET, so that the fold's corner is clear;
//   - it fits the body into 824 of the grid's 1024 points;
//   - it casts the shadow that actool gives an icon.
// The light that the system puts along the edge of BODY stays, so that the icon matches the bundle's own.
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

let arguments = CommandLine.arguments
guard arguments.count == 5, let size = Int(arguments[4]),
  let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: arguments[1]) as CFURL, nil),
  let body = CGImageSourceCreateImageAtIndex(source, 0, nil),
  let svg = try? String(contentsOfFile: arguments[2], encoding: .utf8)
else {
  FileHandle.standardError.write("usage: icon-dock.swift BODY SHEET OUT SIZE\n".data(using: .utf8)!)
  exit(2)
}

/// The first path of an SVG, which must use only the absolute commands `M`, `L`, `Q`, `C` and `Z`.
func firstPath(_ svg: String) -> CGPath? {
  guard let start = svg.range(of: "<path d=\"")?.upperBound else { return nil }
  let data = svg[start...].prefix { $0 != "\"" }
  // A command letter or a minus sign starts a new token, and a space or a comma ends one.
  var tokens: [String] = []
  for character in data {
    if character.isLetter || character == "-" || tokens.isEmpty {
      tokens.append(String(character))
    } else if character == " " || character == "," {
      tokens.append("")
    } else if tokens[tokens.count - 1].first?.isLetter == true {
      tokens.append(String(character))
    } else {
      tokens[tokens.count - 1].append(character)
    }
  }
  let path = CGMutablePath()
  var command: Character = "M"
  var numbers: [CGFloat] = []
  func flush() {
    let p = stride(from: 0, to: numbers.count - 1, by: 2).map { CGPoint(x: numbers[$0], y: numbers[$0 + 1]) }
    switch (command, p.count) {
    case ("M", 1): path.move(to: p[0])
    case ("L", 1): path.addLine(to: p[0])
    case ("Q", 2): path.addQuadCurve(to: p[1], control: p[0])
    case ("C", 3): path.addCurve(to: p[2], control1: p[0], control2: p[1])
    case ("Z", 0): path.closeSubpath()
    default: break
    }
    numbers = []
  }
  for token in tokens where !token.isEmpty {
    if let letter = token.first, letter.isLetter {
      flush()
      command = letter
    } else if let number = Double(token) {
      numbers.append(CGFloat(number))
    }
  }
  flush()
  return path
}

guard let outline = firstPath(svg) else {
  FileHandle.standardError.write("icon-dock: \(arguments[2]) has no path\n".data(using: .utf8)!)
  exit(1)
}
let scale = CGFloat(size) / 1024
let frame = CGRect(x: 100 * scale, y: 100 * scale, width: 824 * scale, height: 824 * scale)
let sRGB = CGColorSpace(name: CGColorSpace.sRGB)!
guard
  let context = CGContext(
    data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: sRGB,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
else { exit(1) }

/// Adds the outline to the context's path, from the SVG's canvas, whose y runs down, to the body's frame.
func addOutline() {
  context.saveGState()
  context.translateBy(x: frame.minX, y: frame.maxY)
  context.scaleBy(x: frame.width / 1024, y: -frame.height / 1024)
  context.addPath(outline)
  context.restoreGState()
}

context.setShadow(offset: CGSize(width: 0, height: -10 * scale), blur: 32 * scale, color: CGColor(gray: 0, alpha: 0.2))
context.beginTransparencyLayer(auxiliaryInfo: nil)
addOutline()
context.clip()
context.draw(body, in: frame)
context.endTransparencyLayer()

guard let image = context.makeImage(),
  let destination = CGImageDestinationCreateWithURL(
    URL(fileURLWithPath: arguments[3]) as CFURL, UTType.png.identifier as CFString, 1, nil)
else { exit(1) }
CGImageDestinationAddImage(destination, image, nil)
guard CGImageDestinationFinalize(destination) else { exit(1) }

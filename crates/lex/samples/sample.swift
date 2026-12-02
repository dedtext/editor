import Foundation
import SwiftUI

/// A line of an order, with its product and how many of it were bought.
struct LineItem: Identifiable, Codable, Hashable {
    let id: UUID
    var product: String
    var quantity: Int
    var price: Decimal

    var total: Decimal { price * Decimal(quantity) }
}

/* A block comment /* that nests */ and closes here. */
enum OrderError: Error, CustomStringConvertible {
    case empty
    case outOfStock(product: String, available: Int)

    var description: String {
        switch self {
        case .empty:
            return "the order is empty"
        case let .outOfStock(product, available):
            return "only \(available) of \(product) left"
        }
    }
}

@MainActor
final class Store: ObservableObject {
    @Published private(set) var items: [LineItem] = []
    private let tax = 0.0825
    private let limit = 1_000
    private var mask = 0xFF_FF

    func add(_ item: LineItem) throws {
        guard item.quantity > 0 else { throw OrderError.empty }
        if let index = items.firstIndex(where: { $0.id == item.id }) {
            items[index].quantity += item.quantity
        } else {
            items.append(item)
        }
    }

    func receipt() async -> String {
        let lines = items.map { "\($0.product) × \($0.quantity)" }
        let raw = #"A raw string with a \n that stays and a "quote""#
        let report = """
            Receipt
            \(lines.joined(separator: "\n"))
            Tax: \(tax * 100)%
            """
        await Task.yield()
        return report + raw
    }

    nonisolated func range() -> ClosedRange<Int> { 1...limit }
}

#if DEBUG
extension Store {
    static var preview: Store {
        let store = Store()
        try? store.add(LineItem(id: UUID(), product: "Tea", quantity: 2, price: 3.5))
        return store
    }
}
#endif

struct ReceiptView: View {
    @StateObject var store: Store
    @State private var text = ""

    var body: some View {
        ScrollView {
            Text(text).font(.system(.body, design: .monospaced))
        }
        .task { text = await store.receipt() }
    }
}

#Preview {
    ReceiptView(store: .preview)
}

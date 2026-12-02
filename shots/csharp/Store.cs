// A sample of C# for the lexer's benchmark, with the forms that it colors.
#nullable enable
using System;
using System.Collections.Generic;
using System.Linq;

namespace Sample.Inventory;

#region Models

/// <summary>An item on a shelf, with its count and price.</summary>
[Serializable]
public sealed record Item(string Name, int Count, decimal Price)
{
    public decimal Total => Count * Price;
}

public interface IStore<T> where T : class
{
    T? Find(string id);
    IEnumerable<T> All();
}

#endregion

public class Store : IStore<Item>
{
    private readonly Dictionary<string, Item> items = new();
    private const double Rate = 6.02E+23;
    private static readonly long Mask = 0xFF_FF_FF_FFL;

    /* A store starts empty,
       and items are added to it one at a time. */
    public Store() { }

    public Item? Find(string id) => items.TryGetValue(id, out var item) ? item : null;

    public IEnumerable<Item> All() => items.Values.OrderBy(i => i.Name);

    public async Task<int> CountAsync(bool cheap = false)
    {
        await Task.Delay(10);
        var path = @"C:\data\""items"".csv";
        var json = """
            { "name": "widget", "count": 3 }
            """;
        foreach (var (name, item) in items)
        {
            if (cheap && item.Price < 1.5m)
            {
                Console.WriteLine($"{name}: {item.Count,5} at {item.Price:C2} from {path} {json.Length}");
            }
        }
#if DEBUG
        Console.WriteLine('\n');
#endif
        return items.Count(pair => pair.Value.Count > 0 && Mask != 0);
    }
}

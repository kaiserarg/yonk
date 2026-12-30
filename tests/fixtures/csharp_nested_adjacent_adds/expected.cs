public class Cart
{
    private readonly List<Entry> entries = [];

    private sealed class Entry
    {
        public int Count;

        public string Sku = "";
    }

    public int Size => entries.Count;
}

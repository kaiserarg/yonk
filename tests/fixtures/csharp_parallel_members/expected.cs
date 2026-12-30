using System;

namespace Shop.Orders
{
    /// <summary>One order.</summary>
    public class Order
    {
        public decimal Total { get; set; }

        public decimal WithTax(decimal rate)
        {
            return Total * (1 + rate);
        }

        public void Clear()
        {
            Total = 0;
        }

        public override string ToString() => $"{{{Total}}}";
    }
}

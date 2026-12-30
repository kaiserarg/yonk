using System;

namespace Shop.Orders
{
    /// <summary>One paid order.</summary>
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
    }
}

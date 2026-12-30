// License header.
#nullable enable
global using System;
extern alias Legacy;
using System.Collections.Generic;
using static System.Math;
using Numbers = System.Collections.Generic.List<int>;

[assembly: System.CLSCompliant(false)]

namespace Acme.Shapes
{
    using System.Text;

    /// <summary>
    /// Anything with an area.
    /// </summary>
    public interface IShape
    {
        double Area();
        string Name { get; }
    }

    // One of the colours.
    [Flags]
    public enum Color : byte
    {
        Red = 1, // warm
        /// <summary>Not warm.</summary>
        Green = 1 << 1,
        Blue = 0x4
    }

    public enum Order { First, Second }

    public delegate int Compare<in T>(T a, T b);

    public record Person(string First, string Last);

    public readonly record struct Point(double X, double Y)
    {
        public double Length => Sqrt(X * X + Y * Y);
    }

    public ref struct Window
    {
        public int Size;
    }

    public class Box
    {
        public object? Value;
    }

    /// <summary>A box of one type.</summary>
    [Serializable]
    public abstract partial class Box<T>(T first) : IShape, IDisposable where T : class
    {
        #region State
        private const int Max = 10, Min = 1;
        [NonSerialized] private T value = first; // the content

        #endregion

        static Box() { }

        public Box(T a, T b) : this(a) { }

        ~Box() { }

        public event EventHandler? Changed;
        public event EventHandler Moved { add { } remove { } }

        /// <summary>The content.</summary>
        public required T Value { get => field; init => field = value; }

        string IShape.Name => "box";

        public T this[int i] => value;

#pragma warning disable CS0618
        public double Area() => 1;
#pragma warning restore CS0618
        public double Area(double scale) { return scale; }

        void IDisposable.Dispose() { }

        public static Box<T> operator +(Box<T> a, Box<T> b) => a;
        public static Box<T> operator /(Box<T> a, Box<T> b) => a;
        public static implicit operator bool(Box<T> b) => true;

        public enum State { Open, Shut }

        private sealed class Node
        {
            public int Depth;

            public string Json() => $$"""
                { "depth": {{Depth}}, "end": "}" }
                """;

            private class Leaf
            {
                public int X;
            }
        }
    }

    public static class Extensions
    {
        extension(string text)
        {
            public bool Blank => text.Length == 0;
        }
    }

    namespace Inner
    {
        class Box { }
    }
}

namespace Other
{
    class Box { }
}

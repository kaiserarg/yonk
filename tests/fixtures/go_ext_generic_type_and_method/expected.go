package gen

type Pair[K comparable, V any] struct {
	Key  K
	Val  V
	Note string
}
func (p Pair[K, V]) Swap() Pair[K, V] {
	q := p
	return q
}

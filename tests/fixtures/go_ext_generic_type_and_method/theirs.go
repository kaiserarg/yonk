package gen

type Pair[K comparable, V any] struct {
	Key K
	Val V
}
func (p Pair[K, V]) Swap() Pair[K, V] {
	q := p
	return q
}

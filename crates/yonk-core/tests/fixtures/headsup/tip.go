package store

type Item struct {
	ID    string
	Price int64
}

type Store interface {
	Get(id string) (Item, error)
}

// Lookup finds an item.
func Lookup(s Store, id string) (Item, error) {
	item, err := s.Get(id)
	return item, err
}

func Count(items []Item) int {
	n := 0
	for range items {
		n++
	}
	return n
}

package store

type Item struct {
	ID    string
	Price int
}

type Store interface {
	Get(id string) (Item, error)
}

func Lookup(s Store, id string) (Item, error) {
	return s.Get(id)
}

func Count(items []Item) int {
	return len(items)
}

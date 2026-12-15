package bench

import "fmt"

type Order struct {
	ID    int
	Total int
	Note  string
}

func (o Order) Summary() string {
	return fmt.Sprintf("#%d", o.ID)
}

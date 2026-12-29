package shop

import "fmt"

func Price(cents int) string {
	return fmt.Sprintf("$%d.%02d", cents/100, cents%100)
}

type Item struct {
	Name  string
	Cents int
}

func Label(it Item) string {
	return it.Name
}

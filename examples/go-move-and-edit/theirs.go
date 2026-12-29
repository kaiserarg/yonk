package shop

import "fmt"

func Price(cents int) string {
	if cents < 0 {
		return "-" + Price(-cents)
	}
	return fmt.Sprintf("$%d.%02d", cents/100, cents%100)
}

type Item struct {
	Name  string
	Cents int
}

func Label(it Item) string {
	return it.Name
}

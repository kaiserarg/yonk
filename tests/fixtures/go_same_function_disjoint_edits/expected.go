package calc

func Total(items []int) int {
	sum := 0 // running total
	for _, x := range items {
		sum += x
	}
	count := len(items)
	log.Println("items", count)
	return sum
}

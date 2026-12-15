package calc

func Total(items []int) int {
	sum := 0
	for _, x := range items {
		sum += x
	}
	count := len(items)
	fmt.Println("items", count)
	return sum
}

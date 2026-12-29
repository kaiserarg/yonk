package bench

// Fee is the 3% card fee on an amount in cents.
func Fee(cents int) int {
	return cents * 3 / 100
}

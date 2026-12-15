package app

var registry = map[string]int{}

func init() {
	registry["a"] = 1
}

func init() {
	registry["b"] = 20
}

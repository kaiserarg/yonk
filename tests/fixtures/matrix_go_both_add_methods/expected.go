package calc

type Counter struct {
	n int
}

func (c *Counter) Increment() {
	c.n++
}

func (c *Counter) Decrement() {
	c.n--
}

func (c *Counter) Reset() {
	c.n = 0
}

func (c *Counter) Get() int {
	return c.n
}

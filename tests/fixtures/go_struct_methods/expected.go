package calc

type Counter struct {
	n int
}

func (c *Counter) Inc() {
	c.n++
}

func (c *Counter) Dec() {
	c.n--
}

func (c *Counter) Reset() {
	c.n = 0
}

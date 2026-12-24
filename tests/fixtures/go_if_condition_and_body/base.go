package q

func (c *manager) TrySync(id string) (string, error) {
	if c.disabled(id) {
		return noPoller, nil
	}
	return c.match(id)
}

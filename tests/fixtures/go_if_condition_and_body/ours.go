package q

func (c *manager) TrySync(id string) (string, bool, error) {
	if c.disabled(id) {
		return noPoller, false, nil
	}
	return c.match(id)
}

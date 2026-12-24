package q

func (c *manager) TrySync(id string) (string, error) {
	if c.failpoints.Trip(skipSync, id) {
		return noPoller, nil
	}
	return c.match(id)
}

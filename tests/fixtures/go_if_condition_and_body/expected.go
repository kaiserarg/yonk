package q

func (c *manager) TrySync(id string) (string, bool, error) {
	if c.failpoints.Trip(skipSync, id) {
		return noPoller, false, nil
	}
	return c.match(id)
}

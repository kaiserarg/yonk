package matching

func (c *physicalTaskQueueManagerImpl) TrySyncMatch(ctx context.Context, task *internalTask) (syncMatchOutcome, bool, error) {
	if !task.isForwarded() {
		c.liveness.markAlive()
		if disable, _ := testhooks.Get(c.testHooks, testhooks.MatchingDisableSyncMatch, c.ns.ID()); disable {
			return syncMatchNoPoller, false, nil
		}
	}

	return c.matcher.Offer(ctx, task)
}

package matching

func (c *physicalTaskQueueManagerImpl) TrySyncMatch(ctx context.Context, task *internalTask) (syncMatchOutcome, bool, error) {
	if !task.isForwarded() {
		c.liveness.markAlive()

		// If failpoint is enabled, the task is persisted and dispatched from the backlog.
		if registry := c.failpointRegistry; registry != nil &&
			SkipSyncMatch.Trip(registry, failpoint.Scope{NamespaceID.Is(c.ns.ID())}...) {
			return syncMatchNoPoller, false, nil
		}
	}

	return c.matcher.Offer(ctx, task)
}

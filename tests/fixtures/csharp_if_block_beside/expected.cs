public class Clock
{
    public long Now() => Ticks();

#if WINDOWS
    private long Ticks() => Native.QueryPrecise();
#else
    private long Ticks() => Posix.Query();
#endif

    public void Reset() { }

    public void Pause() { }
}

public class Timer
{
    public long Start;

    public long Stop;

    public bool Running;
}

using System.Collections.Concurrent;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed class ValidationRunContextTests
{
    [Fact]
    public void TryAllocateTransaction_AssignsOneThrough255ThenExhaustsWithoutReuse()
    {
        var context = new ValidationRunContext();
        var assigned = new List<byte>();

        while (context.TryAllocateTransaction(out byte transactionId))
        {
            assigned.Add(transactionId);
        }

        Assert.Equal(Enumerable.Range(1, 255).Select(value => (byte)value), assigned);
        Assert.False(context.TryAllocateTransaction(out _));
    }

    [Fact]
    public void TryReserveBatteryQuerySequence_ConcurrentRequestsNeverOverlapOrPartiallyReserve()
    {
        var context = new ValidationRunContext();
        var reservations = new ConcurrentBag<byte[]>();

        Parallel.For(
            0,
            64,
            _ =>
            {
                if (context.TryReserveBatteryQuerySequence(out byte[] ids))
                {
                    reservations.Add(ids);
                }
            });

        byte[] assigned = reservations
            .SelectMany(ids => ids)
            .Order()
            .ToArray();

        Assert.Equal(51, reservations.Count);
        Assert.Equal(Enumerable.Range(1, 255).Select(value => (byte)value), assigned);
        Assert.False(context.TryAllocateTransaction(out _));
    }

    [Fact]
    public void TryAcquireActor_ExcludesOtherActorsUntilLeaseIsReleased()
    {
        var context = new ValidationRunContext();

        Assert.True(context.TryAcquireActor(out ValidationRunContext.ActorLease first));
        Assert.False(context.TryAcquireActor(out _));

        first.Dispose();

        Assert.True(context.TryAcquireActor(out ValidationRunContext.ActorLease second));
        second.Dispose();
    }

    [Fact]
    public void TryAcquireActor_ConcurrentAttemptsGrantExactlyOneLease()
    {
        var context = new ValidationRunContext();
        var leases = new ConcurrentBag<ValidationRunContext.ActorLease>();

        Parallel.For(
            0,
            64,
            _ =>
            {
                if (context.TryAcquireActor(out ValidationRunContext.ActorLease lease))
                {
                    leases.Add(lease);
                }
            });

        ValidationRunContext.ActorLease granted = Assert.Single(leases);
        granted.Dispose();
        Assert.True(context.TryAcquireActor(out ValidationRunContext.ActorLease replacement));
        replacement.Dispose();
    }

    private static void Consume(ValidationRunContext context, int count)
    {
        for (int expected = 1; expected <= count; expected++)
        {
            Assert.True(context.TryAllocateTransaction(out byte actual));
            Assert.Equal(expected, actual);
        }
    }
}

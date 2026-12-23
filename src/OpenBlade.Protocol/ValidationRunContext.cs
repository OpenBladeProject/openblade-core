namespace OpenBlade.Protocol;

internal readonly record struct TemporaryFullChargeValidationTransactionIds(
    byte BaselineProtectionQuery,
    byte BaselineTemporaryQuery,
    byte EnableSet,
    byte CandidateProtectionQuery,
    byte CandidateTemporaryQuery,
    byte CancelSet,
    byte RestorationProtectionQuery,
    byte RestorationTemporaryQuery,
    byte EnableGuardQuery,
    byte CancelGuardQuery)
{
    internal byte[] ToArray() =>
        [
            BaselineProtectionQuery,
            BaselineTemporaryQuery,
            EnableSet,
            CandidateProtectionQuery,
            CandidateTemporaryQuery,
            CancelSet,
            RestorationProtectionQuery,
            RestorationTemporaryQuery,
            EnableGuardQuery,
            CancelGuardQuery,
        ];
}

internal sealed class ValidationRunContext
{
    private const int MaximumTransactionId = byte.MaxValue;
    private const int BatteryQuerySequenceTransactionCount = 5;
    private const int TemporaryFullChargeValidationTransactionCount = 10;

    private readonly object sync = new();
    private int nextTransactionId = 1;
    private ActorLease? activeActorLease;

    internal int RemainingTransactions
    {
        get { lock (sync) { return MaximumTransactionId - nextTransactionId + 1; } }
    }

    public bool TryAllocateTransaction(out byte transactionId)
    {
        lock (sync)
        {
            if (nextTransactionId > MaximumTransactionId)
            {
                transactionId = default;
                return false;
            }

            transactionId = (byte)nextTransactionId;
            nextTransactionId++;
            return true;
        }
    }

    public bool TryReserveBatteryQuerySequence(out byte[] transactionIds)
    {
        lock (sync)
        {
            if (nextTransactionId > MaximumTransactionId - BatteryQuerySequenceTransactionCount + 1)
            {
                transactionIds = [];
                return false;
            }

            transactionIds = new byte[BatteryQuerySequenceTransactionCount];
            for (int index = 0; index < transactionIds.Length; index++)
            {
                transactionIds[index] = (byte)(nextTransactionId + index);
            }

            nextTransactionId += BatteryQuerySequenceTransactionCount;
            return true;
        }
    }

    public bool TryReserveTemporaryFullChargeValidation(
        out TemporaryFullChargeValidationTransactionIds ids)
    {
        lock (sync)
        {
            if (nextTransactionId > MaximumTransactionId
                - TemporaryFullChargeValidationTransactionCount + 1)
            {
                ids = default;
                return false;
            }

            byte first = (byte)nextTransactionId;
            ids = new TemporaryFullChargeValidationTransactionIds(
                first,
                (byte)(first + 1),
                (byte)(first + 2),
                (byte)(first + 3),
                (byte)(first + 4),
                (byte)(first + 5),
                (byte)(first + 6),
                (byte)(first + 7),
                (byte)(first + 8),
                (byte)(first + 9));
            nextTransactionId += TemporaryFullChargeValidationTransactionCount;
            return true;
        }
    }

    public bool TryAcquireActor(out ActorLease lease)
    {
        lock (sync)
        {
            if (activeActorLease is not null)
            {
                lease = null!;
                return false;
            }

            lease = new ActorLease(this);
            activeActorLease = lease;
            return true;
        }
    }

    private void ReleaseActor(ActorLease lease)
    {
        lock (sync)
        {
            if (ReferenceEquals(activeActorLease, lease))
            {
                activeActorLease = null;
            }
        }
    }

    internal sealed class ActorLease(ValidationRunContext owner) : IDisposable
    {
        public void Dispose() => owner.ReleaseActor(this);
    }
}

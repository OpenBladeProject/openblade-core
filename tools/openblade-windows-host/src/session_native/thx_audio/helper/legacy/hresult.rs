//! Managed `Marshal.ThrowExceptionForHR`: the exception type a failed
//! HRESULT from the legacy service, its activation or the checks around it
//! raises, which the command names in its error.
//!
//! [`MAPPED`] is recorded from the managed runtime (`parsers.hresults` in
//! `thx-helper-legacy-vectors.json`) over every failure code of the
//! facilities in `FACILITIES`; the tests compare it with the recording.

/// The swept facilities, with the failure bit: FACILITY_NULL, RPC,
/// DISPATCH, STORAGE, ITF, WIN32, WINDOWS and the CLR's URT facility.
#[cfg(test)]
pub(super) const FACILITIES: [u32; 8] = [
    0x8000, 0x8001, 0x8002, 0x8003, 0x8004, 0x8007, 0x8008, 0x8013,
];

/// The failure codes of `FACILITIES` that are not a `COMException`,
/// ascending.
pub(super) const MAPPED: [(u32, &str); 114] = [
    (0x8000000F, "TypeLoadException"),
    (0x80000013, "ObjectDisposedException"),
    (0x8000211D, "AmbiguousMatchException"),
    (0x80004001, "NotImplementedException"),
    (0x80004002, "InvalidCastException"),
    (0x80004003, "NullReferenceException"),
    (0x8002000E, "TargetParameterCountException"),
    (0x80020012, "DivideByZeroException"),
    (0x80030003, "DirectoryNotFoundException"),
    (0x80070002, "FileNotFoundException"),
    (0x80070003, "DirectoryNotFoundException"),
    (0x80070004, "FileLoadException"),
    (0x80070005, "UnauthorizedAccessException"),
    (0x8007000B, "BadImageFormatException"),
    (0x8007000E, "OutOfMemoryException"),
    (0x80070015, "FileNotFoundException"),
    (0x80070020, "FileLoadException"),
    (0x80070021, "FileLoadException"),
    (0x80070026, "EndOfStreamException"),
    (0x80070035, "FileNotFoundException"),
    (0x80070043, "FileNotFoundException"),
    (0x80070057, "ArgumentException"),
    (0x8007006E, "FileLoadException"),
    (0x8007007B, "FileNotFoundException"),
    (0x8007007E, "FileNotFoundException"),
    (0x800700B6, "BadImageFormatException"),
    (0x800700C0, "BadImageFormatException"),
    (0x800700C1, "BadImageFormatException"),
    (0x800700CE, "PathTooLongException"),
    (0x80070216, "ArithmeticException"),
    (0x800703E6, "BadImageFormatException"),
    (0x800703E9, "StackOverflowException"),
    (0x800703ED, "FileLoadException"),
    (0x800703EE, "FileLoadException"),
    (0x80070459, "ArgumentOutOfRangeException"),
    (0x8007045A, "FileLoadException"),
    (0x80070482, "BadImageFormatException"),
    (0x80070485, "FileNotFoundException"),
    (0x80070570, "BadImageFormatException"),
    (0x80070571, "FileLoadException"),
    (0x80070574, "FileNotFoundException"),
    (0x80131013, "TypeUnloadedException"),
    (0x80131016, "FileLoadException"),
    (0x80131018, "BadImageFormatException"),
    (0x8013101B, "BadImageFormatException"),
    (0x80131040, "FileLoadException"),
    (0x80131047, "FileLoadException"),
    (0x80131058, "BadImageFormatException"),
    (0x8013106A, "AmbiguousImplementationException"),
    (0x80131107, "BadImageFormatException"),
    (0x8013110E, "BadImageFormatException"),
    (0x80131124, "BadImageFormatException"),
    (0x80131192, "BadImageFormatException"),
    (0x801311E6, "MethodAccessException"),
    (0x8013141A, "SecurityException"),
    (0x8013141D, "BadImageFormatException"),
    (0x8013141E, "SecurityException"),
    (0x80131420, "SecurityException"),
    (0x80131430, "CryptographicException"),
    (0x80131500, "Exception"),
    (0x80131501, "SystemException"),
    (0x80131502, "ArgumentOutOfRangeException"),
    (0x80131503, "ArrayTypeMismatchException"),
    (0x80131506, "ExecutionEngineException"),
    (0x80131507, "FieldAccessException"),
    (0x80131508, "IndexOutOfRangeException"),
    (0x80131509, "InvalidOperationException"),
    (0x8013150A, "SecurityException"),
    (0x8013150C, "SerializationException"),
    (0x8013150D, "VerificationException"),
    (0x80131510, "MethodAccessException"),
    (0x80131511, "MissingFieldException"),
    (0x80131512, "MissingMemberException"),
    (0x80131513, "MissingMethodException"),
    (0x80131514, "MulticastNotSupportedException"),
    (0x80131515, "NotSupportedException"),
    (0x80131516, "OverflowException"),
    (0x80131517, "RankException"),
    (0x80131518, "SynchronizationLockException"),
    (0x80131519, "ThreadInterruptedException"),
    (0x8013151A, "MemberAccessException"),
    (0x80131520, "ThreadStateException"),
    (0x80131522, "TypeLoadException"),
    (0x80131523, "EntryPointNotFoundException"),
    (0x80131524, "DllNotFoundException"),
    (0x80131525, "ThreadStartException"),
    (0x80131527, "InvalidComObjectException"),
    (0x80131528, "NotFiniteNumberException"),
    (0x80131529, "DuplicateWaitObjectException"),
    (0x80131530, "ThreadAbortException"),
    (0x80131531, "InvalidOleVariantTypeException"),
    (0x80131532, "MissingManifestResourceException"),
    (0x80131533, "SafeArrayTypeMismatchException"),
    (0x80131534, "TypeInitializationException"),
    (0x80131535, "MarshalDirectiveException"),
    (0x80131537, "FormatException"),
    (0x80131538, "SafeArrayRankMismatchException"),
    (0x80131539, "PlatformNotSupportedException"),
    (0x8013153A, "InvalidProgramException"),
    (0x8013153B, "OperationCanceledException"),
    (0x8013153E, "MissingMethodException"),
    (0x80131541, "DataMisalignedException"),
    (0x80131542, "ContractException"),
    (0x80131543, "TypeAccessException"),
    (0x80131578, "InsufficientExecutionStackException"),
    (0x80131600, "ApplicationException"),
    (0x80131601, "InvalidFilterCriteriaException"),
    (0x80131602, "MissingMethodException"),
    (0x80131603, "TargetException"),
    (0x80131604, "MissingMethodException"),
    (0x80131605, "CustomAttributeFormatException"),
    (0x80131620, "IOException"),
    (0x80131621, "FileLoadException"),
    (0x80131622, "ObjectDisposedException"),
];

/// Nothing for a success, else the exception type. A failure outside the
/// swept facilities is a `COMException`, as every unmapped code within
/// them is.
pub(crate) fn check(hresult: i32) -> Result<(), &'static str> {
    if hresult >= 0 {
        return Ok(());
    }
    let code = hresult as u32;
    Err(MAPPED
        .binary_search_by_key(&code, |(mapped, _)| *mapped)
        .map_or("COMException", |index| MAPPED[index].1))
}

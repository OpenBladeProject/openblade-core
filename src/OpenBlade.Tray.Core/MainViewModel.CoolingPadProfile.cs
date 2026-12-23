using OpenBlade.Contracts;

namespace OpenBlade.Tray;

public sealed partial class MainViewModel
{
    /// <summary>Saves the settings running on the pad to the active power profile.</summary>
    public AsyncRelayCommand SaveCoolingPadProfileCommand { get; }

    /// <summary>Makes the active power profile use the settings saved on the cooling pad page again.</summary>
    public AsyncRelayCommand ClearCoolingPadProfileCommand { get; }

    // The row opens the cooling pad page, so both show only while a pad is connected.
    public bool ShowCoolingPadProfile => CoolingPad.IsVisible;

    public bool HasActiveCoolingPadProfile => ActivePowerProfile?.CoolingPad is not null;

    public string ActiveCoolingPadProfileStatus =>
        ActivePowerProfile is not { } profile
            ? TrayText.Get("Waiting for power source")
            : ApplicationSetsCoolingPad
                ? TrayText.Get("The active application profile sets the cooling pad.")
                : profile.CoolingPad is not { } saved
                    ? TrayText.Get("This power profile uses the settings saved on this page.")
                    : CoolingPad.RunningSettings is not { } running
                        ? TrayText.Get("This power profile has its own settings. They apply while OpenBlade controls the pad.")
                        : running.ToProfileEntry() == saved
                            ? TrayText.Get("The settings shown here are saved in this power profile.")
                            : TrayText.Get("This power profile has its own settings. Changes on this page last until the profile changes.");

    private PowerProfile? ActivePowerProfile =>
        ActivePowerSource is PowerSource.PluggedIn or PowerSource.Battery or PowerSource.UsbC && HasConfirmedPowerSource
            ? GetProfile(ActivePowerSource) : null;

    // The running settings are then the application's, not this power profile's.
    private bool ApplicationSetsCoolingPad => latestStatus?.ActiveApplicationProfileId is { } id
        && Profiles.ApplicationProfiles.FirstOrDefault(profile => profile.Enabled && profile.Id == id)?
            .Overrides.ForPowerSource(ActivePowerSource)?.CoolingPad is not null;

    private bool CanSaveCoolingPadProfile => CanMutate && !ApplicationSetsCoolingPad
        && !CoolingPad.HasPendingChange
        && CoolingPad.RunningSettings?.ToProfileEntry() is { } running
        && ActivePowerProfile is { } profile && profile.CoolingPad != running;

    private bool CanClearCoolingPadProfile => CanMutate && HasActiveCoolingPadProfile;

    private Task SaveCoolingPadProfileAsync(object? parameter, CancellationToken token) =>
        CanSaveCoolingPadProfile
            ? PersistCoolingPadProfileAsync(ActivePowerSource, CoolingPad.RunningSettings!.ToProfileEntry(), token)
            : Task.CompletedTask;

    private Task ClearCoolingPadProfileAsync(object? parameter, CancellationToken token) =>
        CanClearCoolingPadProfile
            ? PersistCoolingPadProfileAsync(ActivePowerSource, null, token)
            : Task.CompletedTask;

    private async Task PersistCoolingPadProfileAsync(PowerSource source, CoolingPadSettings? settings, CancellationToken token)
    {
        if (!await BeginProfilePersistenceAsync(token))
        {
            return;
        }
        try
        {
            // The click was for the profile shown then; a power change since makes it stale.
            if (!CanMutate || ActivePowerSource != source)
            {
                return;
            }
            PowerProfile updated = GetProfile(source) with { CoolingPad = settings };
            ProfileSet candidate = source switch
            {
                PowerSource.PluggedIn => Profiles with { PluggedIn = updated },
                PowerSource.Battery => Profiles with { Battery = updated },
                _ => Profiles with { UsbC = updated },
            };
            // Other unsaved profile drafts keep their owners, as with the THX audio profile.
            if (candidate != Profiles)
            {
                await PersistProfileSetAsync(candidate, token);
            }
        }
        finally
        {
            profilePersistenceGate.Release();
        }
    }

    private void NotifyCoolingPadProfile()
    {
        NotifyComputed(nameof(ShowCoolingPadProfile), ShowCoolingPadProfile);
        NotifyComputed(nameof(HasActiveCoolingPadProfile), HasActiveCoolingPadProfile);
        NotifyComputed(nameof(ActiveCoolingPadProfileStatus), ActiveCoolingPadProfileStatus);
        SaveCoolingPadProfileCommand.NotifyCanExecuteChanged();
        ClearCoolingPadProfileCommand.NotifyCanExecuteChanged();
    }
}

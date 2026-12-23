using System.Globalization;
using System.Security.Cryptography;
using System.Text.Json;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

public sealed class LightingCoverageEvidenceTests
{
    [Fact]
    public void CompleteLightingPassCoversEveryModelAndMatchesAdmittedEffectsAndPinnedProofs()
    {
        DirectoryInfo? directory = new(AppContext.BaseDirectory);
        const string relativePath = "evidence/source-reviewed-blades/2026-11-13-complete-lighting-pass.json";
        while (directory is not null && !File.Exists(Path.Combine(directory.FullName, relativePath)))
        {
            directory = directory.Parent;
        }
        Assert.NotNull(directory);
        using JsonDocument document = JsonDocument.Parse(File.ReadAllText(Path.Combine(directory.FullName, relativePath)));
        JsonElement root = document.RootElement;
        JsonElement[] models = root.GetProperty("models").EnumerateArray().ToArray();
        // Two laptops share the number RZ09-0238, so entries are keyed by number and USB product.
        Assert.Equal(CatalogKeys(),
            models.Select(model => Key(model)).Order(StringComparer.Ordinal));
        Assert.All(models, model => Assert.False(string.IsNullOrWhiteSpace(model.GetProperty("primaryEvidence").GetString())));
        foreach (ExperimentalBladeModel profile in ExperimentalBladeModels.All)
        {
            JsonElement model = Assert.Single(models, model => Key(model) == $"{profile.ModelNumber}|{profile.ProductId:X4}");
            Assert.Equal(ExperimentalBladePort.CreateCapabilities(profile, true).LightingEffects.Select(effect => effect.ToString()).Order(StringComparer.Ordinal),
                model.GetProperty("writableEffects").EnumerateArray().Select(effect => effect.GetString()!).Order(StringComparer.Ordinal));
            Assert.Equal(model.TryGetProperty("independentFieldControls", out JsonElement fields) && fields.GetBoolean(),
                ExperimentalBladePort.CreateCapabilities(profile, true).SupportsIndependentLightingControls);
            // Effects without readback cite the exact model's own pinned effect review.
            string? effectReview = ExperimentalBladePort.IntentOnlyMatrixEffectEvidence(profile);
            Assert.Equal(effectReview is null ? null : Path.GetFileName(effectReview),
                model.TryGetProperty("effectReview", out JsonElement review) ? review.GetString() : null);
            if (effectReview is not null)
            {
                Assert.Contains(root.GetProperty("proofs").EnumerateArray(),
                    proof => proof.GetProperty("path").GetString() == Path.GetFileName(effectReview));
            }
        }
        foreach (JsonElement proof in root.GetProperty("proofs").EnumerateArray())
        {
            string file = Path.Combine(directory.FullName, "evidence", "source-reviewed-blades", proof.GetProperty("path").GetString()!);
            Assert.Equal(proof.GetProperty("sha256").GetString(), Convert.ToHexStringLower(SHA256.HashData(File.ReadAllBytes(file))));
        }
        Assert.False(root.GetProperty("physicalValidationPerformed").GetBoolean());
    }

    [Fact]
    public void LightingReviewAccountsForEverySupportedProfileExactlyOnce()
    {
        DirectoryInfo? directory = new(AppContext.BaseDirectory);
        const string relativePath = "evidence/source-reviewed-blades/2026-11-13-lighting-coverage.json";
        while (directory is not null && !File.Exists(Path.Combine(directory.FullName, relativePath)))
        {
            directory = directory.Parent;
        }
        Assert.NotNull(directory);
        using JsonDocument document = JsonDocument.Parse(File.ReadAllText(Path.Combine(directory.FullName, relativePath)));
        JsonElement root = document.RootElement;
        string[] models = new[] { "sourceReviewedModels", "remainingSourceReviewedModels", "existingProfiles" }
            .SelectMany(section => root.GetProperty(section).EnumerateArray()
                .Select(model => Key(model))).ToArray();
        Assert.Equal(models.Length, models.Distinct(StringComparer.Ordinal).Count());
        Assert.Equal(CatalogKeys(), models.Order(StringComparer.Ordinal));
        foreach (JsonElement model in root.GetProperty("sourceReviewedModels").EnumerateArray())
        {
            Assert.True(model.GetProperty("keyboardBrightnessQuery").GetBoolean());
            Assert.True(model.GetProperty("keyboardBrightnessSetter").GetBoolean());
            Assert.False(model.GetProperty("quickEffectsEstablishMatrixReadback").GetBoolean());
            foreach (JsonElement source in model.GetProperty("sources").EnumerateArray())
            {
                Assert.StartsWith("https://apps.razer.com/synapse/products/", source.GetProperty("url").GetString());
                Assert.Matches("^[0-9A-F]{64}$", source.GetProperty("sha256").GetString()!);
            }
        }
    }

    private static IEnumerable<string> CatalogKeys() => RazerBladeModelCatalog.All
        .Select(model => $"{model.ModelNumber}|{model.UsbProductId}").Order(StringComparer.Ordinal);

    // The ledgers name the USB product in four ways; Synapse product numbers equal it.
    private static string Key(JsonElement model)
    {
        string product = model.TryGetProperty("pid", out JsonElement value) || model.TryGetProperty("usbPid", out value)
            || model.TryGetProperty("usbIdentity", out value)
            ? value.GetString()![^4..]
            : model.GetProperty("product").GetInt32().ToString("X4", CultureInfo.InvariantCulture);
        return $"{model.GetProperty("model").GetString()}|{product}";
    }
}

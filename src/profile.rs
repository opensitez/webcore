//! Opt-in cross-thread timing for page loading and rendering.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static ENABLED: AtomicBool = AtomicBool::new(false);
static GROUP_RASTER_CACHE_ENABLED: AtomicBool = AtomicBool::new(true);
static GROUP_RASTER_DIAGNOSTICS: AtomicBool = AtomicBool::new(false);
static INPUT_TIMELINE_ENABLED: AtomicBool = AtomicBool::new(false);
static MEDIA_ENABLED: AtomicBool = AtomicBool::new(false);
static VIDEO_QUEUE_REJECTS: AtomicU64 = AtomicU64::new(0);
static VIDEO_CHANNEL_DROPS: AtomicU64 = AtomicU64::new(0);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static STATE: OnceLock<Mutex<ProfileState>> = OnceLock::new();

/// Enable bounded audio/video worker diagnostics without per-frame logging.
pub fn enable_media() {
    MEDIA_ENABLED.store(true, Ordering::Release);
}

pub(crate) fn media_enabled() -> bool {
    MEDIA_ENABLED.load(Ordering::Acquire)
}

pub(crate) fn record_video_backpressure(channel: bool, frames: usize) {
    if media_enabled() {
        let counter = if channel {
            &VIDEO_CHANNEL_DROPS
        } else {
            &VIDEO_QUEUE_REJECTS
        };
        counter.fetch_add(frames as u64, Ordering::Relaxed);
    }
}

pub(crate) fn video_backpressure() -> (u64, u64) {
    (
        VIDEO_QUEUE_REJECTS.load(Ordering::Relaxed),
        VIDEO_CHANNEL_DROPS.load(Ordering::Relaxed),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Phase {
    NavigationToContentPaint,
    NavigationPrepare,
    NavigationHistoryStore,
    HtmlFetch,
    /// Document reader calls, excluding decoding and synchronous chunk callbacks.
    HtmlRead,
    /// Raw channel send calls (chunks and completion), including backpressure wait.
    HtmlRawHandoff,
    HtmlParse,
    HtmlApply,
    HtmlEmptyBatches,
    HtmlParsedHandoff,
    CssFetch,
    CssParse,
    CssHandoffPrepare,
    CssHandoffMerge,
    CssHandoffIndex,
    CssHandoffAggregate,
    CssHandoffVariables,
    CssHandoffShadow,
    CssFinalizeDefinitions,
    CssIndexAuthenticate,
    CssIndexRebuild,
    CssRootVariableMatch,
    CssRootVariableCapture,
    CssRootVariableResolve,
    CssMathParse,
    ImageQueueWait,
    ImageFetch,
    ImageDecode,
    ResourcePoll,
    StylesheetPoll,
    ImagePoll,
    FontDemand,
    FontInstall,
    FontFamilyResolve,
    FontFamilyDeclaration,
    FontFamilyAxisInspect,
    Cascade,
    CascadeFull,
    LayoutFullCascade,
    LayoutIncrementalCascade,
    LayoutNoCascade,
    CascadeFlatten,
    CascadeMatch,
    CascadeMarkDirty,
    CascadeProbeIndex,
    CascadeProbeSubset,
    CascadeProbeNormalize,
    CascadeProbeNormalizeDrop,
    CascadeProbeMarkSubjects,
    CascadeProbeSubjects,
    CascadeProbePrunedSubjects,
    CascadeApply,
    CascadeApplySerial,
    CascadeApplyStyle,
    CascadeApplySetup,
    CascadeApplyInit,
    CascadeApplyMatches,
    CascadeApplyVariables,
    CascadeApplyVarScope,
    CascadeApplyInlineParse,
    CascadeApplyVarClone,
    CascadeApplyVarResolve,
    CascadeVariableScopeMissParentless,
    CascadeVariableScopeMissOwner,
    CascadeVariableScopeMissAbsent,
    CascadeVariableScopeMissRejected,
    CascadeApplyVarChecks,
    CascadeApplyColorScheme,
    CascadeApplyRules,
    CascadeApplyFinalize,
    CascadeApplyCounters,
    CascadeGeneratedContent,
    AnimationSync,
    TransitionSync,
    Geometry,
    GeometryBoxes,
    LayoutGrid,
    LayoutFlex,
    LayoutIntrinsic,
    InlineTextCollect,
    GeometryFinalize,
    GeometryContainerQueries,
    GeometryContainerQueriesReused,
    GeometryContainerQueriesInterleaved,
    GeometryPrepareSnapshot,
    GeometryPrepareWorker,
    GeometryPrepareFontOwnerDbClone,
    GeometryPrepareFontWorkerConstruct,
    GeometryPrepareFontEnvironmentInstall,
    GeometryPrepareCommit,
    GeometryPrepareUnsupported,
    GeometryPrepareUnsupportedDisconnected,
    GeometryPrepareUnsupportedKind,
    GeometryPrepareUnsupportedSettlement,
    GeometryPrepareUnsupportedMapping,
    GeometryPrepareStale,
    GeometryPrepareRetiredYield,
    GeometryPrepareStaleSize,
    GeometryPrepareStaleGeneration,
    GeometryPrepareStaleViewport,
    GeometryPrepareStaleEngine,
    GeometryPrepareStaleSettlement,
    GeometryPrepareStaleEligibility,
    GeometryPrepareStaleFontSignature,
    GeometryPrepareStaleFontFaces,
    GeometryPrepareStaleFontMetrics,
    GeometryPrepareStaleNodes,
    CascadePrepareSnapshot,
    CascadePrepareWorker,
    CascadePrepareValidate,
    CascadePrepareCommit,
    CascadePrepareCancelBeforeInstall,
    CascadePrepareCancelAfterInstall,
    SettledResizeRetired,
    SettledResizeCascadeFailed,
    SettledResizeGeometryBeginStale,
    SettledResizeGeometryBeginUnsupported,
    SettledResizeGeometryFailed,
    SettledResizeCommitted,
    SettledResizeCascadeCommitted,
    SettledResizeCommitRejected,
    CascadePrepareCancelCursorPrepare,
    CascadePrepareCancelBetweenSteps,
    CascadePrepareCancelBeforeSend,
    CascadePrepareWholePassFallback,
    CascadePrepareResultSent,
    CascadePrepareSendFailed,
    CascadePrepareStaleEpoch,
    CascadePrepareDisconnected,
    CascadePrepareReceivedNone,
    CascadePrepareStaleInputs,
    CascadePrepareUnsupportedOutput,
    CascadePrepareApplied,
    CascadePrepareRetireStylesheet,
    CascadePrepareRetireStyleDirty,
    CascadePrepareRetireSyncBarrier,
    CascadePrepareRetireAdmission,
    InitialGeometryPrepare,
    FrameUpdate,
    RootFrameUpdate,
    ChildFrameUpdate,
    FrameAnimationBounds,
    FrameCssAnimationSample,
    FrameSvgAnimationSample,
    FrameMediaTick,
    DisplayList,
    DisplayListRecord,
    GradientInterpolationPrepare,
    SvgRaster,
    SvgRasterKey,
    SvgRasterTreeKey,
    SvgRasterDomKey,
    SvgRasterPaint,
    SvgRasterHit,
    SvgRasterBypass,
    SvgFilterGraph,
    SvgFilterCopy,
    SvgFilterCopiedBytes,
    SvgFilterAlpha,
    SvgFilterColorConvert,
    SvgFilterColorTableInit,
    DisplayListSegments,
    DisplayListRetain,
    TileRaster,
    TileComposite,
    FixedReplay,
    FixedBuild,
    FixedRegionRefresh,
    FixedComposite,
    FixedDirect,
    FixedCacheHit,
    FixedFullRebuiltPixels,
    FixedRegionRebuiltPixels,
    FixedCompositePixels,
    ContentCache,
    DirectReplay,
    Render,
    RetainedScrollBuild,
    RetainedScrollComposite,
    BrowserDraw,
    BrowserPagePaint,
    BrowserChromeRender,
    BrowserResizeCommit,
    FontSystemPrepare,
    FontSystemSetup,
    PlatformSoftwareSetup,
    PlatformNativeSetup,
    PlatformPrepare,
    PlatformDraw,
    PlatformBufferAcquire,
    PlatformConvert,
    PlatformConvertedPixels,
    PlatformChromeConversions,
    PlatformBufferAgeZero,
    PlatformBufferAgeOne,
    PlatformBufferAgeMultiple,
    PlatformChromeRejectNonSoftware,
    PlatformChromeRejectNoCurrent,
    PlatformChromeRejectNoPrevious,
    PlatformChromeRejectPresent,
    PlatformChromeRejectAge,
    PlatformChromeRejectChanged,
    PlatformChromeRejectDimensions,
    PlatformChromeRejectScale,
    PlatformChromeRejectRows,
    PlatformChromeRejectStorage,
    PlatformChromeRejectCoverage,
    BrowserChromeRejectInspector,
    BrowserChromeRejectLinkPreview,
    BrowserChromeRejectMenu,
    BrowserChromeRejectSuggestions,
    BrowserChromeRejectVideo,
    BrowserChromeRejectPictures,
    BrowserChromeRejectBase,
    BrowserChromeRejectScrollLayer,
    BrowserChromeRejectMediaTokens,
    BrowserChromeRejectInputToken,
    BrowserChromeRejectPageProof,
    BrowserChromeCertificateAdmitted,
    PlatformPresent,
    PlatformImageCreate,
    PlatformUpload,
    PlatformCommit,
    VideoLayerPresent,
    ScrollPaint,
    RasterFill,
    RasterImage,
    RasterText,
    RasterShadow,
    RasterShadowBuild,
    RasterShadowBlit,
    RasterLayer,
    RasterOpacityPush,
    RasterOpacityPop,
    RasterOpacityCacheHit,
    RasterOpacityCacheMiss,
    RasterClip,
    RasterClipMaskBuild,
    FramePaintResource,
    FramePaintAnimatedImage,
    FramePaintCssAnimation,
    FramePaintSvgAnimation,
    FramePaintVideo,
    FramePaintOther,
    BrowserIdle,
    BrowserVideoSelection,
    MediaOpen,
    MediaRead,
    MediaBufferRead,
    MediaDemux,
    MediaVideoDecode,
    MediaAudioDecode,
    InputMouseMove,
    InputWheel,
    InputCursor,
    InputHitTest,
    InputHitContext,
    InputHitTraversal,
    InputInertFilter,
    InputHoverStyle,
    EmbeddedUpdate,
    WakeHtmlPublish,
    WakeHtmlReadyBatch,
    WakeBrowserChanged,
    WakeFrameCallback,
    WakeCascadeCompletion,
    WakeGeometryVisible,
    WakeGeometryCompletion,
    IdleHtmlPresentationWait,
    IdleStreamUpdateAttempt,
    IdleStreamUpdateDeferred,
    IdleSchedulerWait,
    IdleSchedulerTimer,
    EventLoopTimerWake,
    EventLoopCancelledWait,
    EventLoopPollWake,
    EventLoopUserEvent,
    EventLoopWindowEvent,
    IdleCascadePendingPoll,
    IdleGeometryPendingPoll,
    IdlePendingStartup,
    IdlePendingStartupFontRetry,
    IdleNativePresentationWait,
    RedrawNativePresentationRequest,
    CompletedViewportReuse,
    GroupRasterMissContext,
    GroupRasterMissGeometry,
    GroupRasterMissDamage,
    GroupRasterMissClip,
    GroupRasterMissFonts,
    GroupRasterMissCommands,
    GroupRasterMissNoExactResident,
    GroupRasterEvictions,
    GroupRasterEvictedBytes,
    GeometryRetireRunning,
    GeometryRetireCompleted,
    GeometryRetireAppliedCleanup,
    GeometryRetireStaleCleanup,
    GeometryRetireUnsupportedRecovery,
    GeometryRetireCauseCss,
    GeometryRetireCauseHtml,
    GeometryRetireCauseFonts,
    GeometryRetireCauseIntrinsicImage,
    GeometryRetireCauseViewport,
    GeometryRetireCauseHistory,
    GeometryRetireCauseMedia,
    GeometryRetireCauseNavigation,
    GeometryRetireCausePolicy,
    GeometryRetireCauseGenericStyle,
    GeometryRetireCauseGenericLayout,
    GeometryRetireCauseCheckpoint,
    GeometryRetireCauseAdmission,
    ImagePollStopNoReceiver,
    ImagePollStopZeroLimit,
    ImagePollStopCountLimit,
    ImagePollStopTimeLimit,
    ImagePollStopEmptyWaiting,
    ImagePollStopEmptyComplete,
    ImagePollStopDisconnected,
    GeometryAdmissionImageStopNoReceiver,
    GeometryAdmissionImageStopZeroLimit,
    GeometryAdmissionImageStopCountLimit,
    GeometryAdmissionImageStopTimeLimit,
    GeometryAdmissionImageStopEmptyWaiting,
    GeometryAdmissionImageStopEmptyComplete,
    GeometryAdmissionImageStopDisconnected,
    ImagePollEvidencePolls,
    ImagePollEvidenceProcessed,
    ImagePollEvidenceDimensionMessages,
    ImagePollEvidenceParticipationFreeDimensionMessages,
    ImagePollEvidenceParticipationFreeFailureMessages,
    ImagePollEvidenceParticipationAvoidedPolls,
    ImagePollEvidenceNaturalChangedCopies,
    ImagePollEvidenceRelayoutPolls,
    GeometryAdmissionImagePolls,
    GeometryAdmissionImageProcessed,
    GeometryAdmissionImageDimensionMessages,
    GeometryAdmissionImageParticipationFreeDimensionMessages,
    GeometryAdmissionImageParticipationFreeFailureMessages,
    GeometryAdmissionImageParticipationAvoidedPolls,
    GeometryAdmissionImageNaturalChangedCopies,
    GeometryAdmissionImageRelayoutPolls,
    GeometryAdmissionResourceRelayout,
    GeometryAdmissionNoImageObservation,
    ReplayFillReplay,
    ReplayFillAligned,
    ReplayFillFractionalMask,
    ReplayFillRounded,
    ReplayFillGenericRect,
    ReplayFillGenericRounded,
    ReplayFillEmpty,
    ReplayFillRejectAlpha,
    ReplayFillRejectAffine,
    ReplayFillRejectScale,
    ReplayFillRejectEdges,
    ReplayFillRejectMask,
    ReplayFillRejectInterior,
    ReplayFillRejectPath,
    ReplayFillRejectAllocation,
    ReplayFillGeometryPixels,
    ReplayFillSupportPixels,
    ReplayFillMaskBytes,
    ReplayFillDirectPixels,
    ReplayFillRasterPixels,
    ReplayFillCornerMaskBytes,
    ReplayFillTargetPixels,
    ReplayFillDirtyPixels,
}

impl Phase {
    pub const ALL: [Self; Self::ReplayFillDirtyPixels as usize + 1] = [
        Self::NavigationToContentPaint,
        Self::NavigationPrepare,
        Self::NavigationHistoryStore,
        Self::HtmlFetch,
        Self::HtmlRead,
        Self::HtmlRawHandoff,
        Self::HtmlParse,
        Self::HtmlApply,
        Self::HtmlEmptyBatches,
        Self::HtmlParsedHandoff,
        Self::CssFetch,
        Self::CssParse,
        Self::CssHandoffPrepare,
        Self::CssHandoffMerge,
        Self::CssHandoffIndex,
        Self::CssHandoffAggregate,
        Self::CssHandoffVariables,
        Self::CssHandoffShadow,
        Self::CssFinalizeDefinitions,
        Self::CssIndexAuthenticate,
        Self::CssIndexRebuild,
        Self::CssRootVariableMatch,
        Self::CssRootVariableCapture,
        Self::CssRootVariableResolve,
        Self::CssMathParse,
        Self::ImageQueueWait,
        Self::ImageFetch,
        Self::ImageDecode,
        Self::ResourcePoll,
        Self::StylesheetPoll,
        Self::ImagePoll,
        Self::FontDemand,
        Self::FontInstall,
        Self::FontFamilyResolve,
        Self::FontFamilyDeclaration,
        Self::FontFamilyAxisInspect,
        Self::Cascade,
        Self::CascadeFull,
        Self::LayoutFullCascade,
        Self::LayoutIncrementalCascade,
        Self::LayoutNoCascade,
        Self::CascadeFlatten,
        Self::CascadeMatch,
        Self::CascadeMarkDirty,
        Self::CascadeProbeIndex,
        Self::CascadeProbeSubset,
        Self::CascadeProbeNormalize,
        Self::CascadeProbeNormalizeDrop,
        Self::CascadeProbeMarkSubjects,
        Self::CascadeProbeSubjects,
        Self::CascadeProbePrunedSubjects,
        Self::CascadeApply,
        Self::CascadeApplySerial,
        Self::CascadeApplyStyle,
        Self::CascadeApplySetup,
        Self::CascadeApplyInit,
        Self::CascadeApplyMatches,
        Self::CascadeApplyVariables,
        Self::CascadeApplyVarScope,
        Self::CascadeApplyInlineParse,
        Self::CascadeApplyVarClone,
        Self::CascadeApplyVarResolve,
        Self::CascadeVariableScopeMissParentless,
        Self::CascadeVariableScopeMissOwner,
        Self::CascadeVariableScopeMissAbsent,
        Self::CascadeVariableScopeMissRejected,
        Self::CascadeApplyVarChecks,
        Self::CascadeApplyColorScheme,
        Self::CascadeApplyRules,
        Self::CascadeApplyFinalize,
        Self::CascadeApplyCounters,
        Self::CascadeGeneratedContent,
        Self::AnimationSync,
        Self::TransitionSync,
        Self::Geometry,
        Self::GeometryBoxes,
        Self::LayoutGrid,
        Self::LayoutFlex,
        Self::LayoutIntrinsic,
        Self::InlineTextCollect,
        Self::GeometryFinalize,
        Self::GeometryContainerQueries,
        Self::GeometryContainerQueriesReused,
        Self::GeometryContainerQueriesInterleaved,
        Self::GeometryPrepareSnapshot,
        Self::GeometryPrepareWorker,
        Self::GeometryPrepareFontOwnerDbClone,
        Self::GeometryPrepareFontWorkerConstruct,
        Self::GeometryPrepareFontEnvironmentInstall,
        Self::GeometryPrepareCommit,
        Self::GeometryPrepareUnsupported,
        Self::GeometryPrepareUnsupportedDisconnected,
        Self::GeometryPrepareUnsupportedKind,
        Self::GeometryPrepareUnsupportedSettlement,
        Self::GeometryPrepareUnsupportedMapping,
        Self::GeometryPrepareStale,
        Self::GeometryPrepareRetiredYield,
        Self::GeometryPrepareStaleSize,
        Self::GeometryPrepareStaleGeneration,
        Self::GeometryPrepareStaleViewport,
        Self::GeometryPrepareStaleEngine,
        Self::GeometryPrepareStaleSettlement,
        Self::GeometryPrepareStaleEligibility,
        Self::GeometryPrepareStaleFontSignature,
        Self::GeometryPrepareStaleFontFaces,
        Self::GeometryPrepareStaleFontMetrics,
        Self::GeometryPrepareStaleNodes,
        Self::CascadePrepareSnapshot,
        Self::CascadePrepareWorker,
        Self::CascadePrepareValidate,
        Self::CascadePrepareCommit,
        Self::CascadePrepareCancelBeforeInstall,
        Self::CascadePrepareCancelAfterInstall,
        Self::SettledResizeRetired,
        Self::SettledResizeCascadeFailed,
        Self::SettledResizeGeometryBeginStale,
        Self::SettledResizeGeometryBeginUnsupported,
        Self::SettledResizeGeometryFailed,
        Self::SettledResizeCommitted,
        Self::SettledResizeCascadeCommitted,
        Self::SettledResizeCommitRejected,
        Self::CascadePrepareCancelCursorPrepare,
        Self::CascadePrepareCancelBetweenSteps,
        Self::CascadePrepareCancelBeforeSend,
        Self::CascadePrepareWholePassFallback,
        Self::CascadePrepareResultSent,
        Self::CascadePrepareSendFailed,
        Self::CascadePrepareStaleEpoch,
        Self::CascadePrepareDisconnected,
        Self::CascadePrepareReceivedNone,
        Self::CascadePrepareStaleInputs,
        Self::CascadePrepareUnsupportedOutput,
        Self::CascadePrepareApplied,
        Self::CascadePrepareRetireStylesheet,
        Self::CascadePrepareRetireStyleDirty,
        Self::CascadePrepareRetireSyncBarrier,
        Self::CascadePrepareRetireAdmission,
        Self::InitialGeometryPrepare,
        Self::FrameUpdate,
        Self::RootFrameUpdate,
        Self::ChildFrameUpdate,
        Self::FrameAnimationBounds,
        Self::FrameCssAnimationSample,
        Self::FrameSvgAnimationSample,
        Self::FrameMediaTick,
        Self::DisplayList,
        Self::DisplayListRecord,
        Self::GradientInterpolationPrepare,
        Self::SvgRaster,
        Self::SvgRasterKey,
        Self::SvgRasterTreeKey,
        Self::SvgRasterDomKey,
        Self::SvgRasterPaint,
        Self::SvgRasterHit,
        Self::SvgRasterBypass,
        Self::SvgFilterGraph,
        Self::SvgFilterCopy,
        Self::SvgFilterCopiedBytes,
        Self::SvgFilterAlpha,
        Self::SvgFilterColorConvert,
        Self::SvgFilterColorTableInit,
        Self::DisplayListSegments,
        Self::DisplayListRetain,
        Self::TileRaster,
        Self::TileComposite,
        Self::FixedReplay,
        Self::FixedBuild,
        Self::FixedRegionRefresh,
        Self::FixedComposite,
        Self::FixedDirect,
        Self::FixedCacheHit,
        Self::FixedFullRebuiltPixels,
        Self::FixedRegionRebuiltPixels,
        Self::FixedCompositePixels,
        Self::ContentCache,
        Self::DirectReplay,
        Self::Render,
        Self::RetainedScrollBuild,
        Self::RetainedScrollComposite,
        Self::BrowserDraw,
        Self::BrowserPagePaint,
        Self::BrowserChromeRender,
        Self::BrowserResizeCommit,
        Self::FontSystemPrepare,
        Self::FontSystemSetup,
        Self::PlatformSoftwareSetup,
        Self::PlatformNativeSetup,
        Self::PlatformPrepare,
        Self::PlatformDraw,
        Self::PlatformBufferAcquire,
        Self::PlatformConvert,
        Self::PlatformConvertedPixels,
        Self::PlatformChromeConversions,
        Self::PlatformBufferAgeZero,
        Self::PlatformBufferAgeOne,
        Self::PlatformBufferAgeMultiple,
        Self::PlatformChromeRejectNonSoftware,
        Self::PlatformChromeRejectNoCurrent,
        Self::PlatformChromeRejectNoPrevious,
        Self::PlatformChromeRejectPresent,
        Self::PlatformChromeRejectAge,
        Self::PlatformChromeRejectChanged,
        Self::PlatformChromeRejectDimensions,
        Self::PlatformChromeRejectScale,
        Self::PlatformChromeRejectRows,
        Self::PlatformChromeRejectStorage,
        Self::PlatformChromeRejectCoverage,
        Self::BrowserChromeRejectInspector,
        Self::BrowserChromeRejectLinkPreview,
        Self::BrowserChromeRejectMenu,
        Self::BrowserChromeRejectSuggestions,
        Self::BrowserChromeRejectVideo,
        Self::BrowserChromeRejectPictures,
        Self::BrowserChromeRejectBase,
        Self::BrowserChromeRejectScrollLayer,
        Self::BrowserChromeRejectMediaTokens,
        Self::BrowserChromeRejectInputToken,
        Self::BrowserChromeRejectPageProof,
        Self::BrowserChromeCertificateAdmitted,
        Self::PlatformPresent,
        Self::PlatformImageCreate,
        Self::PlatformUpload,
        Self::PlatformCommit,
        Self::VideoLayerPresent,
        Self::ScrollPaint,
        Self::RasterFill,
        Self::RasterImage,
        Self::RasterText,
        Self::RasterShadow,
        Self::RasterShadowBuild,
        Self::RasterShadowBlit,
        Self::RasterLayer,
        Self::RasterOpacityPush,
        Self::RasterOpacityPop,
        Self::RasterOpacityCacheHit,
        Self::RasterOpacityCacheMiss,
        Self::RasterClip,
        Self::RasterClipMaskBuild,
        Self::FramePaintResource,
        Self::FramePaintAnimatedImage,
        Self::FramePaintCssAnimation,
        Self::FramePaintSvgAnimation,
        Self::FramePaintVideo,
        Self::FramePaintOther,
        Self::BrowserIdle,
        Self::BrowserVideoSelection,
        Self::MediaOpen,
        Self::MediaRead,
        Self::MediaBufferRead,
        Self::MediaDemux,
        Self::MediaVideoDecode,
        Self::MediaAudioDecode,
        Self::InputMouseMove,
        Self::InputWheel,
        Self::InputCursor,
        Self::InputHitTest,
        Self::InputHitContext,
        Self::InputHitTraversal,
        Self::InputInertFilter,
        Self::InputHoverStyle,
        Self::EmbeddedUpdate,
        Self::WakeHtmlPublish,
        Self::WakeHtmlReadyBatch,
        Self::WakeBrowserChanged,
        Self::WakeFrameCallback,
        Self::WakeCascadeCompletion,
        Self::WakeGeometryVisible,
        Self::WakeGeometryCompletion,
        Self::IdleHtmlPresentationWait,
        Self::IdleStreamUpdateAttempt,
        Self::IdleStreamUpdateDeferred,
        Self::IdleSchedulerWait,
        Self::IdleSchedulerTimer,
        Self::EventLoopTimerWake,
        Self::EventLoopCancelledWait,
        Self::EventLoopPollWake,
        Self::EventLoopUserEvent,
        Self::EventLoopWindowEvent,
        Self::IdleCascadePendingPoll,
        Self::IdleGeometryPendingPoll,
        Self::IdlePendingStartup,
        Self::IdlePendingStartupFontRetry,
        Self::IdleNativePresentationWait,
        Self::RedrawNativePresentationRequest,
        Self::CompletedViewportReuse,
        Self::GroupRasterMissContext,
        Self::GroupRasterMissGeometry,
        Self::GroupRasterMissDamage,
        Self::GroupRasterMissClip,
        Self::GroupRasterMissFonts,
        Self::GroupRasterMissCommands,
        Self::GroupRasterMissNoExactResident,
        Self::GroupRasterEvictions,
        Self::GroupRasterEvictedBytes,
        Self::GeometryRetireRunning,
        Self::GeometryRetireCompleted,
        Self::GeometryRetireAppliedCleanup,
        Self::GeometryRetireStaleCleanup,
        Self::GeometryRetireUnsupportedRecovery,
        Self::GeometryRetireCauseCss,
        Self::GeometryRetireCauseHtml,
        Self::GeometryRetireCauseFonts,
        Self::GeometryRetireCauseIntrinsicImage,
        Self::GeometryRetireCauseViewport,
        Self::GeometryRetireCauseHistory,
        Self::GeometryRetireCauseMedia,
        Self::GeometryRetireCauseNavigation,
        Self::GeometryRetireCausePolicy,
        Self::GeometryRetireCauseGenericStyle,
        Self::GeometryRetireCauseGenericLayout,
        Self::GeometryRetireCauseCheckpoint,
        Self::GeometryRetireCauseAdmission,
        Self::ImagePollStopNoReceiver,
        Self::ImagePollStopZeroLimit,
        Self::ImagePollStopCountLimit,
        Self::ImagePollStopTimeLimit,
        Self::ImagePollStopEmptyWaiting,
        Self::ImagePollStopEmptyComplete,
        Self::ImagePollStopDisconnected,
        Self::GeometryAdmissionImageStopNoReceiver,
        Self::GeometryAdmissionImageStopZeroLimit,
        Self::GeometryAdmissionImageStopCountLimit,
        Self::GeometryAdmissionImageStopTimeLimit,
        Self::GeometryAdmissionImageStopEmptyWaiting,
        Self::GeometryAdmissionImageStopEmptyComplete,
        Self::GeometryAdmissionImageStopDisconnected,
        Self::ImagePollEvidencePolls,
        Self::ImagePollEvidenceProcessed,
        Self::ImagePollEvidenceDimensionMessages,
        Self::ImagePollEvidenceParticipationFreeDimensionMessages,
        Self::ImagePollEvidenceParticipationFreeFailureMessages,
        Self::ImagePollEvidenceParticipationAvoidedPolls,
        Self::ImagePollEvidenceNaturalChangedCopies,
        Self::ImagePollEvidenceRelayoutPolls,
        Self::GeometryAdmissionImagePolls,
        Self::GeometryAdmissionImageProcessed,
        Self::GeometryAdmissionImageDimensionMessages,
        Self::GeometryAdmissionImageParticipationFreeDimensionMessages,
        Self::GeometryAdmissionImageParticipationFreeFailureMessages,
        Self::GeometryAdmissionImageParticipationAvoidedPolls,
        Self::GeometryAdmissionImageNaturalChangedCopies,
        Self::GeometryAdmissionImageRelayoutPolls,
        Self::GeometryAdmissionResourceRelayout,
        Self::GeometryAdmissionNoImageObservation,
        Self::ReplayFillReplay,
        Self::ReplayFillAligned,
        Self::ReplayFillFractionalMask,
        Self::ReplayFillRounded,
        Self::ReplayFillGenericRect,
        Self::ReplayFillGenericRounded,
        Self::ReplayFillEmpty,
        Self::ReplayFillRejectAlpha,
        Self::ReplayFillRejectAffine,
        Self::ReplayFillRejectScale,
        Self::ReplayFillRejectEdges,
        Self::ReplayFillRejectMask,
        Self::ReplayFillRejectInterior,
        Self::ReplayFillRejectPath,
        Self::ReplayFillRejectAllocation,
        Self::ReplayFillGeometryPixels,
        Self::ReplayFillSupportPixels,
        Self::ReplayFillMaskBytes,
        Self::ReplayFillDirectPixels,
        Self::ReplayFillRasterPixels,
        Self::ReplayFillCornerMaskBytes,
        Self::ReplayFillTargetPixels,
        Self::ReplayFillDirtyPixels,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::ReplayFillReplay => "replay_fill_replay",
            Self::ReplayFillAligned => "replay_fill_aligned",
            Self::ReplayFillFractionalMask => "replay_fill_fractional_mask",
            Self::ReplayFillRounded => "replay_fill_rounded",
            Self::ReplayFillGenericRect => "replay_fill_generic_rect",
            Self::ReplayFillGenericRounded => "replay_fill_generic_rounded",
            Self::ReplayFillEmpty => "replay_fill_empty",
            Self::ReplayFillRejectAlpha => "replay_fill_reject_alpha",
            Self::ReplayFillRejectAffine => "replay_fill_reject_affine",
            Self::ReplayFillRejectScale => "replay_fill_reject_scale",
            Self::ReplayFillRejectEdges => "replay_fill_reject_edges",
            Self::ReplayFillRejectMask => "replay_fill_reject_mask",
            Self::ReplayFillRejectInterior => "replay_fill_reject_interior",
            Self::ReplayFillRejectPath => "replay_fill_reject_path",
            Self::ReplayFillRejectAllocation => "replay_fill_reject_allocation",
            Self::ReplayFillGeometryPixels => "replay_fill_geometry_aabb_pixels",
            Self::ReplayFillSupportPixels => "replay_fill_support_aabb_pixels",
            Self::ReplayFillMaskBytes => "replay_fill_mask_bytes_inspected",
            Self::ReplayFillDirectPixels => "replay_fill_direct_write_pixels",
            Self::ReplayFillRasterPixels => "replay_fill_raster_aabb_pixels",
            Self::ReplayFillCornerMaskBytes => "replay_fill_corner_mask_bytes_copied",
            Self::ReplayFillTargetPixels => "replay_fill_target_pixels",
            Self::ReplayFillDirtyPixels => "replay_fill_dirty_aabb_pixels",
            Self::GeometryRetireRunning => "geometry_retire_running",
            Self::GeometryRetireCompleted => "geometry_retire_completed",
            Self::GeometryRetireAppliedCleanup => "geometry_retire_applied_cleanup",
            Self::GeometryRetireStaleCleanup => "geometry_retire_stale_cleanup",
            Self::GeometryRetireUnsupportedRecovery => "geometry_retire_unsupported_recovery",
            Self::GeometryRetireCauseCss => "geometry_retire_cause_css",
            Self::GeometryRetireCauseHtml => "geometry_retire_cause_html",
            Self::GeometryRetireCauseFonts => "geometry_retire_cause_fonts",
            Self::GeometryRetireCauseIntrinsicImage => "geometry_retire_cause_intrinsic_image",
            Self::GeometryRetireCauseViewport => "geometry_retire_cause_viewport",
            Self::GeometryRetireCauseHistory => "geometry_retire_cause_history",
            Self::GeometryRetireCauseMedia => "geometry_retire_cause_media",
            Self::GeometryRetireCauseNavigation => "geometry_retire_cause_navigation",
            Self::GeometryRetireCausePolicy => "geometry_retire_cause_policy",
            Self::GeometryRetireCauseGenericStyle => "geometry_retire_cause_generic_style",
            Self::GeometryRetireCauseGenericLayout => "geometry_retire_cause_generic_layout",
            Self::GeometryRetireCauseCheckpoint => "geometry_retire_cause_checkpoint",
            Self::GeometryRetireCauseAdmission => "geometry_retire_cause_admission",
            Self::ImagePollStopNoReceiver => "image_poll_stop_no_receiver",
            Self::ImagePollStopZeroLimit => "image_poll_stop_zero_limit",
            Self::ImagePollStopCountLimit => "image_poll_stop_count_limit",
            Self::ImagePollStopTimeLimit => "image_poll_stop_time_limit",
            Self::ImagePollStopEmptyWaiting => "image_poll_stop_empty_waiting",
            Self::ImagePollStopEmptyComplete => "image_poll_stop_empty_complete",
            Self::ImagePollStopDisconnected => "image_poll_stop_disconnected",
            Self::GeometryAdmissionImageStopNoReceiver => "geometry_admission_image_stop_no_receiver",
            Self::GeometryAdmissionImageStopZeroLimit => "geometry_admission_image_stop_zero_limit",
            Self::GeometryAdmissionImageStopCountLimit => "geometry_admission_image_stop_count_limit",
            Self::GeometryAdmissionImageStopTimeLimit => "geometry_admission_image_stop_time_limit",
            Self::GeometryAdmissionImageStopEmptyWaiting => "geometry_admission_image_stop_empty_waiting",
            Self::GeometryAdmissionImageStopEmptyComplete => "geometry_admission_image_stop_empty_complete",
            Self::GeometryAdmissionImageStopDisconnected => "geometry_admission_image_stop_disconnected",
            Self::ImagePollEvidencePolls => "image_poll_evidence_polls",
            Self::ImagePollEvidenceProcessed => "image_poll_evidence_processed",
            Self::ImagePollEvidenceDimensionMessages => "image_poll_evidence_dimension_messages",
            Self::ImagePollEvidenceParticipationFreeDimensionMessages => "image_poll_evidence_participation_free_dimension_messages",
            Self::ImagePollEvidenceParticipationFreeFailureMessages => "image_poll_evidence_participation_free_failure_messages",
            Self::ImagePollEvidenceParticipationAvoidedPolls => "image_poll_evidence_participation_avoided_polls",
            Self::ImagePollEvidenceNaturalChangedCopies => "image_poll_evidence_natural_changed_copies",
            Self::ImagePollEvidenceRelayoutPolls => "image_poll_evidence_relayout_polls",
            Self::GeometryAdmissionImagePolls => "geometry_admission_image_polls",
            Self::GeometryAdmissionImageProcessed => "geometry_admission_image_processed",
            Self::GeometryAdmissionImageDimensionMessages => "geometry_admission_image_dimension_messages",
            Self::GeometryAdmissionImageParticipationFreeDimensionMessages => "geometry_admission_image_participation_free_dimension_messages",
            Self::GeometryAdmissionImageParticipationFreeFailureMessages => "geometry_admission_image_participation_free_failure_messages",
            Self::GeometryAdmissionImageParticipationAvoidedPolls => "geometry_admission_image_participation_avoided_polls",
            Self::GeometryAdmissionImageNaturalChangedCopies => "geometry_admission_image_natural_changed_copies",
            Self::GeometryAdmissionImageRelayoutPolls => "geometry_admission_image_relayout_polls",
            Self::GeometryAdmissionResourceRelayout => "geometry_admission_resource_relayout",
            Self::GeometryAdmissionNoImageObservation => "geometry_admission_no_image_observation",
            Self::GroupRasterMissContext => "group_raster_miss_context",
            Self::GroupRasterMissGeometry => "group_raster_miss_geometry",
            Self::GroupRasterMissDamage => "group_raster_miss_damage",
            Self::GroupRasterMissClip => "group_raster_miss_clip",
            Self::GroupRasterMissFonts => "group_raster_miss_fonts",
            Self::GroupRasterMissCommands => "group_raster_miss_commands",
            Self::GroupRasterMissNoExactResident => "group_raster_miss_no_exact_resident",
            Self::GroupRasterEvictions => "group_raster_evictions",
            Self::GroupRasterEvictedBytes => "group_raster_evicted_bytes",
            Self::RetainedScrollBuild => "retained_scroll_build",
            Self::RetainedScrollComposite => "retained_scroll_composite",
            Self::InputMouseMove => "input_mouse_move",
            Self::InputWheel => "input_wheel",
            Self::InputCursor => "input_cursor",
            Self::InputHitTest => "input_hit_test",
            Self::InputHitContext => "input_hit_context",
            Self::InputHitTraversal => "input_hit_traversal",
            Self::InputInertFilter => "input_inert_filter",
            Self::InputHoverStyle => "input_hover_style",
            Self::EmbeddedUpdate => "embedded_update",
            Self::NavigationToContentPaint => "navigation_to_content_paint",
            Self::NavigationPrepare => "navigation_prepare",
            Self::NavigationHistoryStore => "navigation_history_store",
            Self::HtmlFetch => "html_fetch",
            Self::HtmlRead => "html_read",
            Self::HtmlRawHandoff => "html_raw_handoff",
            Self::HtmlParse => "html_parse",
            Self::HtmlApply => "html_apply",
            Self::HtmlEmptyBatches => "html_empty_batches",
            Self::HtmlParsedHandoff => "html_parsed_handoff",
            Self::CssFetch => "css_fetch",
            Self::CssParse => "css_parse",
            Self::CssHandoffPrepare => "css_handoff_prepare",
            Self::CssHandoffMerge => "css_handoff_merge",
            Self::CssHandoffIndex => "css_handoff_index",
            Self::CssHandoffAggregate => "css_handoff_aggregate",
            Self::CssHandoffVariables => "css_handoff_variables",
            Self::CssHandoffShadow => "css_handoff_shadow",
            Self::CssFinalizeDefinitions => "css_finalize_definitions",
            Self::CssIndexAuthenticate => "css_index_authenticate",
            Self::CssIndexRebuild => "css_index_rebuild",
            Self::CssRootVariableMatch => "css_root_variable_match",
            Self::CssRootVariableCapture => "css_root_variable_capture",
            Self::CssRootVariableResolve => "css_root_variable_resolve",
            Self::CssMathParse => "css_math_parse",
            Self::ImageQueueWait => "image_queue_wait",
            Self::ImageFetch => "image_fetch",
            Self::ImageDecode => "image_decode",
            Self::ResourcePoll => "resource_poll",
            Self::StylesheetPoll => "stylesheet_poll",
            Self::ImagePoll => "image_poll",
            Self::FontDemand => "font_demand",
            Self::FontInstall => "font_install",
            Self::FontFamilyResolve => "font_family_resolve",
            Self::FontFamilyDeclaration => "font_family_declaration",
            Self::FontFamilyAxisInspect => "font_family_axis_inspect",
            Self::Cascade => "cascade",
            Self::CascadeFull => "full_cascade",
            Self::LayoutFullCascade => "layout_full_cascade",
            Self::LayoutIncrementalCascade => "layout_incremental_cascade",
            Self::LayoutNoCascade => "layout_no_cascade",
            Self::CascadeFlatten => "cascade_flatten",
            Self::CascadeMatch => "cascade_match",
            Self::CascadeMarkDirty => "cascade_mark_dirty",
            Self::CascadeProbeIndex => "cascade_probe_index",
            Self::CascadeProbeSubset => "cascade_probe_subset",
            Self::CascadeProbeNormalize => "cascade_probe_normalize",
            Self::CascadeProbeNormalizeDrop => "cascade_probe_normalize_drop",
            Self::CascadeProbeMarkSubjects => "cascade_probe_mark_subjects",
            Self::CascadeProbeSubjects => "cascade_probe_subjects",
            Self::CascadeProbePrunedSubjects => "cascade_probe_pruned_subjects",
            Self::CascadeApply => "cascade_apply",
            Self::CascadeApplySerial => "cascade_apply_serial",
            Self::CascadeApplyStyle => "cascade_apply_style",
            Self::CascadeApplySetup => "cascade_apply_setup",
            Self::CascadeApplyInit => "cascade_apply_init",
            Self::CascadeApplyMatches => "cascade_apply_matches",
            Self::CascadeApplyVariables => "cascade_apply_variables",
            Self::CascadeApplyVarScope => "cascade_apply_var_scope",
            Self::CascadeApplyInlineParse => "cascade_apply_inline_parse",
            Self::CascadeApplyVarClone => "cascade_apply_var_clone",
            Self::CascadeApplyVarResolve => "cascade_apply_var_resolve",
            Self::CascadeVariableScopeMissParentless => "cascade_variable_scope_miss_parentless",
            Self::CascadeVariableScopeMissOwner => "cascade_variable_scope_miss_owner",
            Self::CascadeVariableScopeMissAbsent => "cascade_variable_scope_miss_absent",
            Self::CascadeVariableScopeMissRejected => "cascade_variable_scope_miss_rejected",
            Self::CascadeApplyVarChecks => "cascade_apply_var_checks",
            Self::CascadeApplyColorScheme => "cascade_apply_color_scheme",
            Self::CascadeApplyRules => "cascade_apply_rules",
            Self::CascadeApplyFinalize => "cascade_apply_finalize",
            Self::CascadeApplyCounters => "cascade_apply_counters",
            Self::CascadeGeneratedContent => "cascade_generated_content",
            Self::AnimationSync => "animation_sync",
            Self::TransitionSync => "transition_sync",
            Self::Geometry => "geometry",
            Self::GeometryBoxes => "geometry_boxes",
            Self::LayoutGrid => "layout_grid",
            Self::LayoutFlex => "layout_flex",
            Self::LayoutIntrinsic => "layout_intrinsic",
            Self::InlineTextCollect => "inline_text_collect",
            Self::GeometryFinalize => "geometry_finalize",
            Self::GeometryContainerQueries => "geometry_container_queries",
            Self::GeometryContainerQueriesReused => "geometry_container_queries_reused",
            Self::GeometryContainerQueriesInterleaved => "geometry_container_queries_interleaved",
            Self::GeometryPrepareSnapshot => "geometry_prepare_snapshot",
            Self::GeometryPrepareWorker => "geometry_prepare_worker",
            Self::GeometryPrepareFontOwnerDbClone => "geometry_prepare_font_owner_db_clone",
            Self::GeometryPrepareFontWorkerConstruct => "geometry_prepare_font_worker_construct",
            Self::GeometryPrepareFontEnvironmentInstall => "geometry_prepare_font_environment_install",
            Self::GeometryPrepareCommit => "geometry_prepare_commit",
            Self::GeometryPrepareUnsupported => "geometry_prepare_unsupported",
            Self::GeometryPrepareUnsupportedDisconnected => "geometry_prepare_unsupported_disconnected",
            Self::GeometryPrepareUnsupportedKind => "geometry_prepare_unsupported_kind",
            Self::GeometryPrepareUnsupportedSettlement => "geometry_prepare_unsupported_settlement",
            Self::GeometryPrepareUnsupportedMapping => "geometry_prepare_unsupported_mapping",
            Self::GeometryPrepareStale => "geometry_prepare_stale",
            Self::GeometryPrepareRetiredYield => "geometry_prepare_retired_yield",
            Self::GeometryPrepareStaleSize => "geometry_prepare_stale_size",
            Self::GeometryPrepareStaleGeneration => "geometry_prepare_stale_generation",
            Self::GeometryPrepareStaleViewport => "geometry_prepare_stale_viewport",
            Self::GeometryPrepareStaleEngine => "geometry_prepare_stale_engine",
            Self::GeometryPrepareStaleSettlement => "geometry_prepare_stale_settlement",
            Self::GeometryPrepareStaleEligibility => "geometry_prepare_stale_eligibility",
            Self::GeometryPrepareStaleFontSignature => "geometry_prepare_stale_font_signature",
            Self::GeometryPrepareStaleFontFaces => "geometry_prepare_stale_font_faces",
            Self::GeometryPrepareStaleFontMetrics => "geometry_prepare_stale_font_metrics",
            Self::GeometryPrepareStaleNodes => "geometry_prepare_stale_nodes",
            Self::CascadePrepareSnapshot => "cascade_prepare_snapshot",
            Self::CascadePrepareWorker => "cascade_prepare_worker",
            Self::CascadePrepareValidate => "cascade_prepare_validate",
            Self::CascadePrepareCommit => "cascade_prepare_commit",
            Self::CascadePrepareCancelBeforeInstall => "cascade_prepare_cancel_before_install",
            Self::CascadePrepareCancelAfterInstall => "cascade_prepare_cancel_after_install",
            Self::SettledResizeRetired => "settled_resize_retired",
            Self::SettledResizeCascadeFailed => "settled_resize_cascade_failed",
            Self::SettledResizeGeometryBeginStale => "settled_resize_geometry_begin_stale",
            Self::SettledResizeGeometryBeginUnsupported => "settled_resize_geometry_begin_unsupported",
            Self::SettledResizeGeometryFailed => "settled_resize_geometry_failed",
            Self::SettledResizeCommitted => "settled_resize_committed",
            Self::SettledResizeCascadeCommitted => "settled_resize_cascade_committed",
            Self::SettledResizeCommitRejected => "settled_resize_commit_rejected",
            Self::CascadePrepareCancelCursorPrepare => "cascade_prepare_cancel_cursor_prepare",
            Self::CascadePrepareCancelBetweenSteps => "cascade_prepare_cancel_between_steps",
            Self::CascadePrepareCancelBeforeSend => "cascade_prepare_cancel_before_send",
            Self::CascadePrepareWholePassFallback => "cascade_prepare_whole_pass_fallback",
            Self::CascadePrepareResultSent => "cascade_prepare_result_sent",
            Self::CascadePrepareSendFailed => "cascade_prepare_send_failed",
            Self::CascadePrepareStaleEpoch => "cascade_prepare_stale_epoch",
            Self::CascadePrepareDisconnected => "cascade_prepare_disconnected",
            Self::CascadePrepareReceivedNone => "cascade_prepare_received_none",
            Self::CascadePrepareStaleInputs => "cascade_prepare_stale_inputs",
            Self::CascadePrepareUnsupportedOutput => "cascade_prepare_unsupported_output",
            Self::CascadePrepareApplied => "cascade_prepare_applied",
            Self::CascadePrepareRetireStylesheet => "cascade_prepare_retire_stylesheet",
            Self::CascadePrepareRetireStyleDirty => "cascade_prepare_retire_style_dirty",
            Self::CascadePrepareRetireSyncBarrier => "cascade_prepare_retire_sync_barrier",
            Self::CascadePrepareRetireAdmission => "cascade_prepare_retire_admission",
            Self::InitialGeometryPrepare => "initial_geometry_prepare",
            Self::FrameUpdate => "frame_update",
            Self::RootFrameUpdate => "root_frame_update",
            Self::ChildFrameUpdate => "child_frame_update",
            Self::FrameAnimationBounds => "frame_animation_bounds",
            Self::FrameCssAnimationSample => "frame_css_animation_sample",
            Self::FrameSvgAnimationSample => "frame_svg_animation_sample",
            Self::FrameMediaTick => "frame_media_tick",
            Self::DisplayList => "display_list",
            Self::DisplayListRecord => "display_list_record",
            Self::GradientInterpolationPrepare => "gradient_interpolation_prepare",
            Self::SvgRaster => "svg_raster",
            Self::SvgRasterKey => "svg_raster_key",
            Self::SvgRasterTreeKey => "svg_raster_tree_key",
            Self::SvgRasterDomKey => "svg_raster_dom_key",
            Self::SvgRasterPaint => "svg_raster_paint",
            Self::SvgRasterHit => "svg_raster_hit",
            Self::SvgRasterBypass => "svg_raster_bypass",
            Self::SvgFilterGraph => "svg_filter_graph",
            Self::SvgFilterCopy => "svg_filter_copy",
            Self::SvgFilterCopiedBytes => "svg_filter_copied_bytes",
            Self::SvgFilterAlpha => "svg_filter_alpha",
            Self::SvgFilterColorConvert => "svg_filter_color_convert",
            Self::SvgFilterColorTableInit => "svg_filter_color_table_init",
            Self::DisplayListSegments => "display_list_segments",
            Self::DisplayListRetain => "display_list_retain",
            Self::TileRaster => "tile_raster",
            Self::TileComposite => "tile_composite",
            Self::FixedReplay => "fixed_replay",
            Self::FixedBuild => "fixed_build",
            Self::FixedRegionRefresh => "fixed_region_refresh",
            Self::FixedComposite => "fixed_composite",
            Self::FixedDirect => "fixed_direct",
            Self::FixedCacheHit => "fixed_cache_hit",
            Self::FixedFullRebuiltPixels => "fixed_full_rebuilt_pixels",
            Self::FixedRegionRebuiltPixels => "fixed_region_rebuilt_pixels",
            Self::FixedCompositePixels => "fixed_composite_pixels",
            Self::ContentCache => "content_cache",
            Self::DirectReplay => "direct_replay",
            Self::Render => "render",
            Self::BrowserDraw => "browser_draw",
            Self::BrowserPagePaint => "browser_page_paint",
            Self::BrowserChromeRender => "browser_chrome_render",
            Self::BrowserResizeCommit => "browser_resize_commit",
            Self::FontSystemPrepare => "font_system_prepare",
            Self::FontSystemSetup => "font_system_setup",
            Self::PlatformSoftwareSetup => "platform_software_setup",
            Self::PlatformNativeSetup => "platform_native_setup",
            Self::PlatformPrepare => "platform_prepare",
            Self::PlatformDraw => "platform_draw",
            Self::PlatformBufferAcquire => "platform_buffer_acquire",
            Self::PlatformConvert => "platform_convert",
            Self::PlatformConvertedPixels => "platform_converted_pixels",
            Self::PlatformChromeConversions => "platform_chrome_conversions",
            Self::PlatformBufferAgeZero => "platform_buffer_age_zero",
            Self::PlatformBufferAgeOne => "platform_buffer_age_one",
            Self::PlatformBufferAgeMultiple => "platform_buffer_age_multiple",
            Self::PlatformChromeRejectNonSoftware => "platform_chrome_reject_non_software",
            Self::PlatformChromeRejectNoCurrent => "platform_chrome_reject_no_current",
            Self::PlatformChromeRejectNoPrevious => "platform_chrome_reject_no_previous",
            Self::PlatformChromeRejectPresent => "platform_chrome_reject_present",
            Self::PlatformChromeRejectAge => "platform_chrome_reject_age",
            Self::PlatformChromeRejectChanged => "platform_chrome_reject_changed",
            Self::PlatformChromeRejectDimensions => "platform_chrome_reject_dimensions",
            Self::PlatformChromeRejectScale => "platform_chrome_reject_scale",
            Self::PlatformChromeRejectRows => "platform_chrome_reject_rows",
            Self::PlatformChromeRejectStorage => "platform_chrome_reject_storage",
            Self::PlatformChromeRejectCoverage => "platform_chrome_reject_coverage",
            Self::BrowserChromeRejectInspector => "browser_chrome_reject_inspector",
            Self::BrowserChromeRejectLinkPreview => "browser_chrome_reject_link_preview",
            Self::BrowserChromeRejectMenu => "browser_chrome_reject_menu",
            Self::BrowserChromeRejectSuggestions => "browser_chrome_reject_suggestions",
            Self::BrowserChromeRejectVideo => "browser_chrome_reject_video",
            Self::BrowserChromeRejectPictures => "browser_chrome_reject_pictures",
            Self::BrowserChromeRejectBase => "browser_chrome_reject_base",
            Self::BrowserChromeRejectScrollLayer => "browser_chrome_reject_scroll_layer",
            Self::BrowserChromeRejectMediaTokens => "browser_chrome_reject_media_tokens",
            Self::BrowserChromeRejectInputToken => "browser_chrome_reject_input_token",
            Self::BrowserChromeRejectPageProof => "browser_chrome_reject_page_proof",
            Self::BrowserChromeCertificateAdmitted => "browser_chrome_certificate_admitted",
            Self::PlatformPresent => "platform_present",
            Self::PlatformImageCreate => "platform_image_create",
            Self::PlatformUpload => "platform_upload",
            Self::PlatformCommit => "platform_commit",
            Self::VideoLayerPresent => "video_layer_present",
            Self::ScrollPaint => "scroll_paint",
            Self::RasterFill => "raster_fill",
            Self::RasterImage => "raster_image",
            Self::RasterText => "raster_text",
            Self::RasterShadow => "raster_shadow",
            Self::RasterShadowBuild => "raster_shadow_build",
            Self::RasterShadowBlit => "raster_shadow_blit",
            Self::RasterLayer => "raster_layer",
            Self::RasterOpacityPush => "raster_opacity_push",
            Self::RasterOpacityPop => "raster_opacity_pop",
            Self::RasterOpacityCacheHit => "raster_opacity_cache_hit",
            Self::RasterOpacityCacheMiss => "raster_opacity_cache_miss",
            Self::RasterClip => "raster_clip",
            Self::RasterClipMaskBuild => "raster_clip_mask_build",
            Self::FramePaintResource => "frame_paint_resource",
            Self::FramePaintAnimatedImage => "frame_paint_animated_image",
            Self::FramePaintCssAnimation => "frame_paint_css_animation",
            Self::FramePaintSvgAnimation => "frame_paint_svg_animation",
            Self::FramePaintVideo => "frame_paint_video",
            Self::FramePaintOther => "frame_paint_other",
            Self::BrowserIdle => "browser_idle",
            Self::WakeHtmlPublish => "wake_html_publish",
            Self::WakeHtmlReadyBatch => "wake_html_ready_batch",
            Self::WakeBrowserChanged => "wake_browser_changed",
            Self::WakeFrameCallback => "wake_frame_callback",
            Self::WakeCascadeCompletion => "wake_cascade_completion",
            Self::WakeGeometryVisible => "wake_geometry_visible",
            Self::WakeGeometryCompletion => "wake_geometry_completion",
            Self::IdleHtmlPresentationWait => "idle_html_presentation_wait",
            Self::IdleStreamUpdateAttempt => "idle_stream_update_attempt",
            Self::IdleStreamUpdateDeferred => "idle_stream_update_deferred",
            Self::IdleSchedulerWait => "idle_scheduler_wait",
            Self::IdleSchedulerTimer => "idle_scheduler_timer",
            Self::EventLoopTimerWake => "event_loop_timer_wake",
            Self::EventLoopCancelledWait => "event_loop_cancelled_wait",
            Self::EventLoopPollWake => "event_loop_poll_wake",
            Self::EventLoopUserEvent => "event_loop_user_event",
            Self::EventLoopWindowEvent => "event_loop_window_event",
            Self::IdleCascadePendingPoll => "idle_cascade_pending_poll",
            Self::IdleGeometryPendingPoll => "idle_geometry_pending_poll",
            Self::IdlePendingStartup => "idle_pending_startup",
            Self::IdlePendingStartupFontRetry => "idle_pending_startup_font_retry",
            Self::IdleNativePresentationWait => "idle_native_presentation_wait",
            Self::RedrawNativePresentationRequest => "redraw_native_presentation_request",
            Self::CompletedViewportReuse => "completed_viewport_reuse",
            Self::BrowserVideoSelection => "browser_video_selection",
            Self::MediaOpen => "media_open",
            Self::MediaRead => "media_read",
            Self::MediaBufferRead => "media_buffer_read",
            Self::MediaDemux => "media_demux",
            Self::MediaVideoDecode => "media_video_decode",
            Self::MediaAudioDecode => "media_audio_decode",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub count: u64,
    pub total_ns: u64,
    pub max_ns: u64,
}

impl Timing {
    fn add_count(&mut self, count: u64) {
        self.count = self.count.saturating_add(count);
    }

    fn add(&mut self, duration: Duration) {
        let ns = duration.as_nanos().min(u64::MAX as u128) as u64;
        self.count += 1;
        self.total_ns = self.total_ns.saturating_add(ns);
        self.max_ns = self.max_ns.max(ns);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum FillStat {
    Replay,
    Aligned,
    FractionalMask,
    Rounded,
    GenericRect,
    GenericRounded,
    Empty,
    RejectAlpha,
    RejectAffine,
    RejectScale,
    RejectEdges,
    RejectMask,
    RejectInterior,
    RejectPath,
    RejectAllocation,
    GeometryPixels,
    SupportPixels,
    MaskBytes,
    DirectPixels,
    RasterPixels,
    CornerMaskBytes,
    TargetPixels,
    DirtyPixels,
}

impl FillStat {
    pub(crate) const ALL: [Self; 23] = [
        Self::Replay,
        Self::Aligned,
        Self::FractionalMask,
        Self::Rounded,
        Self::GenericRect,
        Self::GenericRounded,
        Self::Empty,
        Self::RejectAlpha,
        Self::RejectAffine,
        Self::RejectScale,
        Self::RejectEdges,
        Self::RejectMask,
        Self::RejectInterior,
        Self::RejectPath,
        Self::RejectAllocation,
        Self::GeometryPixels,
        Self::SupportPixels,
        Self::MaskBytes,
        Self::DirectPixels,
        Self::RasterPixels,
        Self::CornerMaskBytes,
        Self::TargetPixels,
        Self::DirtyPixels,
    ];

    fn phase(self) -> Phase {
        match self {
            Self::Replay => Phase::ReplayFillReplay,
            Self::Aligned => Phase::ReplayFillAligned,
            Self::FractionalMask => Phase::ReplayFillFractionalMask,
            Self::Rounded => Phase::ReplayFillRounded,
            Self::GenericRect => Phase::ReplayFillGenericRect,
            Self::GenericRounded => Phase::ReplayFillGenericRounded,
            Self::Empty => Phase::ReplayFillEmpty,
            Self::RejectAlpha => Phase::ReplayFillRejectAlpha,
            Self::RejectAffine => Phase::ReplayFillRejectAffine,
            Self::RejectScale => Phase::ReplayFillRejectScale,
            Self::RejectEdges => Phase::ReplayFillRejectEdges,
            Self::RejectMask => Phase::ReplayFillRejectMask,
            Self::RejectInterior => Phase::ReplayFillRejectInterior,
            Self::RejectPath => Phase::ReplayFillRejectPath,
            Self::RejectAllocation => Phase::ReplayFillRejectAllocation,
            Self::GeometryPixels => Phase::ReplayFillGeometryPixels,
            Self::SupportPixels => Phase::ReplayFillSupportPixels,
            Self::MaskBytes => Phase::ReplayFillMaskBytes,
            Self::DirectPixels => Phase::ReplayFillDirectPixels,
            Self::RasterPixels => Phase::ReplayFillRasterPixels,
            Self::CornerMaskBytes => Phase::ReplayFillCornerMaskBytes,
            Self::TargetPixels => Phase::ReplayFillTargetPixels,
            Self::DirtyPixels => Phase::ReplayFillDirtyPixels,
        }
    }
}

/// Replay-local work units; pixel areas are device-space bounding rectangles,
/// not a claim about scan-converter visits or nonzero mask pixels.
#[derive(Default)]
pub(crate) struct FillProfileBatch {
    pub(crate) stats: [Timing; FillStat::ALL.len()],
    pub(crate) raster_fill: Timing,
}

impl FillProfileBatch {
    pub(crate) fn count(&mut self, stat: FillStat, count: u64) {
        self.stats[stat as usize].add_count(count);
    }

    pub(crate) fn elapsed(&mut self, stat: FillStat, elapsed: Duration) {
        self.stats[stat as usize].add(elapsed);
    }
}

#[derive(Clone, Debug)]
pub struct ResourceTiming {
    pub kind: &'static str,
    pub url: String,
    pub source: &'static str,
    pub bytes: usize,
    pub duration_ns: u64,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub elapsed: Duration,
    pub timings: [Timing; Phase::ALL.len()],
    pub resources: Vec<ResourceTiming>,
    pub rejections: Vec<Rejection>,
    pub input_timeline: Vec<InputTimelineEvent>,
    pub input_timeline_dropped: u64,
}

#[derive(Clone, Debug)]
pub struct InputTimelineEvent {
    pub sequence: u64,
    pub at_ms: f64,
    pub kind: &'static str,
    pub source: &'static str,
    pub position: Option<(f32, f32)>,
    pub redraw: Option<bool>,
    pub physical_size: (u32, u32),
    pub dpr: f32,
    pub queue_ms: Option<f64>,
}

const INPUT_TIMELINE_CAPACITY: usize = 512;

pub(crate) fn input_timeline_enabled() -> bool {
    INPUT_TIMELINE_ENABLED.load(Ordering::Relaxed) && is_enabled()
}

pub(crate) fn set_input_timeline_enabled(enabled: bool) {
    INPUT_TIMELINE_ENABLED.store(enabled, Ordering::Relaxed);
}

pub(crate) fn record_input_timeline(
    kind: &'static str,
    source: &'static str,
    position: Option<(f32, f32)>,
    redraw: Option<bool>,
    physical_size: (u32, u32),
    dpr: f32,
    queue_delay: Option<Duration>,
) {
    if !input_timeline_enabled() {
        return;
    }
    let mut profile = state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let sample = InputTimelineEvent {
        sequence: profile.input_timeline_sequence,
        at_ms: profile.started.elapsed().as_secs_f64() * 1000.0,
        kind,
        source,
        position,
        redraw,
        physical_size,
        dpr,
        queue_ms: queue_delay.map(|duration| duration.as_secs_f64() * 1000.0),
    };
    profile.push_input_timeline(sample);
}

struct ProfileState {
    epoch: u64,
    started: Instant,
    timings: [Timing; Phase::ALL.len()],
    resources: Vec<ResourceTiming>,
    rejections: VecDeque<Rejection>,
    pending_scroll: Option<Instant>,
    input_timeline: VecDeque<InputTimelineEvent>,
    input_timeline_sequence: u64,
    input_timeline_dropped: u64,
}

impl ProfileState {
    fn push_input_timeline(&mut self, sample: InputTimelineEvent) {
        self.input_timeline_sequence = self.input_timeline_sequence.saturating_add(1);
        if self.input_timeline.len() == INPUT_TIMELINE_CAPACITY {
            self.input_timeline.pop_front();
            self.input_timeline_dropped = self.input_timeline_dropped.saturating_add(1);
        }
        self.input_timeline.push_back(sample);
    }
    fn new(epoch: u64) -> Self {
        Self {
            epoch,
            started: Instant::now(),
            timings: [Timing::default(); Phase::ALL.len()],
            resources: Vec::new(),
            rejections: VecDeque::new(),
            pending_scroll: None,
            input_timeline: VecDeque::new(),
            input_timeline_sequence: 0,
            input_timeline_dropped: 0,
        }
    }
}

fn state() -> &'static Mutex<ProfileState> {
    STATE.get_or_init(|| Mutex::new(ProfileState::new(EPOCH.load(Ordering::Relaxed))))
}

pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
    set_input_timeline_enabled(
        std::env::var("WEBCORE_PROFILE_INPUT_TIMELINE").as_deref() == Ok("1"),
    );
    reset();
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub(crate) fn disable() {
    ENABLED.store(false, Ordering::Relaxed);
    set_input_timeline_enabled(false);
}

pub(crate) fn set_group_raster_cache_enabled(enabled: bool) {
    if is_enabled() {
        GROUP_RASTER_CACHE_ENABLED.store(enabled, Ordering::Relaxed);
    }
}

pub(crate) fn group_raster_cache_enabled() -> bool {
    !is_enabled() || GROUP_RASTER_CACHE_ENABLED.load(Ordering::Relaxed)
}

fn set_group_raster_diagnostics_when(flag: &AtomicBool, profiling: bool, enabled: bool) -> bool {
    if !profiling { return false; }
    flag.store(enabled, Ordering::Relaxed);
    true
}

fn group_raster_diagnostics_when(flag: &AtomicBool, profiling: impl FnOnce() -> bool) -> bool {
    flag.load(Ordering::Relaxed) && profiling()
}

pub(crate) fn set_group_raster_diagnostics(enabled: bool) -> bool {
    set_group_raster_diagnostics_when(&GROUP_RASTER_DIAGNOSTICS, is_enabled(), enabled)
}

pub(crate) fn group_raster_diagnostics_enabled() -> bool {
    // Load the opt-in flag first: ordinary and timing-only runs stop here.
    group_raster_diagnostics_when(&GROUP_RASTER_DIAGNOSTICS, is_enabled)
}

#[test]
fn group_raster_diagnostics_flag_requires_profile_and_defaults_off() {
    let flag = AtomicBool::new(false);
    let mut probes = 0;
    assert!(!group_raster_diagnostics_when(&flag, || { probes += 1; true }));
    assert_eq!(probes, 0, "disabled diagnostics must not probe profiling");
    assert!(!set_group_raster_diagnostics_when(&flag, false, true));
    assert!(!flag.load(Ordering::Relaxed));
    assert!(set_group_raster_diagnostics_when(&flag, true, true));
    assert!(group_raster_diagnostics_when(&flag, || true));
    assert!(!group_raster_diagnostics_when(&flag, || false));
    assert!(set_group_raster_diagnostics_when(&flag, true, false));
    assert!(!group_raster_diagnostics_when(&flag, || true));
}

pub(crate) fn source_wake(
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    phase: Phase,
) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
    source_wake_when(wake, phase, is_enabled(), |phase| record_count(phase, 1))
}

fn source_wake_when(
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    phase: Phase,
    enabled: bool,
    record: impl Fn(Phase) + Send + Sync + 'static,
) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
    if !enabled { return wake; }
    wake.map(|wake| std::sync::Arc::new(move || {
        record(phase);
        wake();
    }) as std::sync::Arc<dyn Fn() + Send + Sync>)
}

pub fn epoch() -> u64 {
    EPOCH.load(Ordering::Relaxed)
}

pub fn reset() {
    if !is_enabled() {
        return;
    }
    let epoch = EPOCH.fetch_add(1, Ordering::Relaxed) + 1;
    *state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = ProfileState::new(epoch);
}

pub struct Span {
    phase: Phase,
    started: Option<Instant>,
    epoch: u64,
}

pub fn span(phase: Phase) -> Span {
    let enabled = is_enabled();
    Span {
        phase,
        started: enabled.then(Instant::now),
        epoch: if enabled { EPOCH.load(Ordering::Relaxed) } else { 0 },
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(started) = self.started {
            record_epoch(self.phase, started.elapsed(), self.epoch);
        }
    }
}

fn record_epoch(phase: Phase, duration: Duration, epoch: u64) {
    let mut profile = state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    add_timing_for_epoch(&mut profile, phase, duration, epoch);
}

fn add_timing_for_epoch(profile: &mut ProfileState, phase: Phase, duration: Duration, epoch: u64) {
    if profile.epoch == epoch { profile.timings[phase as usize].add(duration); }
}

/// Charge work to its originating request, never to a later profile reset.
pub(crate) fn record_for(epoch: u64, phase: Phase, duration: Duration) {
    record_for_when(is_enabled(), epoch, phase, duration, record_epoch);
}

fn record_for_when(enabled: bool, epoch: u64, phase: Phase, duration: Duration,
    record: impl FnOnce(Phase, Duration, u64)) {
    if enabled { record(phase, duration, epoch); }
}

pub fn record(phase: Phase, duration: Duration) {
    if is_enabled() {
        record_epoch(phase, duration, EPOCH.load(Ordering::Relaxed));
    }
}

/// Add non-timing work units in one batch, without a lock for each DOM node.
pub(crate) fn record_count(phase: Phase, count: u64) {
    if !is_enabled() || count == 0 { return; }
    let epoch = EPOCH.load(Ordering::Relaxed);
    let mut profile = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if profile.epoch == epoch {
        let timing = &mut profile.timings[phase as usize];
        timing.add_count(count);
    }
}

pub fn mark_scroll_input() {
    if !is_enabled() {
        return;
    }
    let mut profile = state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    profile.pending_scroll.get_or_insert_with(Instant::now);
}

pub fn finish_scroll_paint() {
    if !is_enabled() {
        return;
    }
    let mut profile = state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(started) = profile.pending_scroll.take() {
        profile.timings[Phase::ScrollPaint as usize].add(started.elapsed());
    }
}

pub fn record_resource_for(
    epoch: u64,
    kind: &'static str,
    url: &str,
    source: &'static str,
    bytes: usize,
    duration: Duration,
) {
    if !is_enabled() {
        return;
    }
    let mut profile = state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if profile.epoch != epoch {
        return;
    }
    let sample = ResourceTiming {
        kind,
        url: url.to_string(),
        source,
        bytes,
        duration_ns: duration.as_nanos().min(u64::MAX as u128) as u64,
    };
    add_resource(&mut profile, sample);
}

fn add_resource(profile: &mut ProfileState, sample: ResourceTiming) {
    if profile.resources.len() < 128 {
        profile.resources.push(sample);
    } else if let Some((index, shortest)) = profile
        .resources
        .iter()
        .enumerate()
        .min_by_key(|(_, entry)| entry.duration_ns)
        && sample.duration_ns > shortest.duration_ns
    {
        profile.resources[index] = sample;
    }
}

fn add_fill_batch(profile: &mut ProfileState, epoch: u64, batch: &FillProfileBatch,
    resources: impl IntoIterator<Item = ResourceTiming>) {
    if profile.epoch != epoch { return; }
    for stat in FillStat::ALL {
        let source = batch.stats[stat as usize];
        let target = &mut profile.timings[stat.phase() as usize];
        target.count = target.count.saturating_add(source.count);
        target.total_ns = target.total_ns.saturating_add(source.total_ns);
        target.max_ns = target.max_ns.max(source.max_ns);
    }
    let target = &mut profile.timings[Phase::RasterFill as usize];
    target.count = target.count.saturating_add(batch.raster_fill.count);
    target.total_ns = target.total_ns.saturating_add(batch.raster_fill.total_ns);
    target.max_ns = target.max_ns.max(batch.raster_fill.max_ns);
    for resource in resources { add_resource(profile, resource); }
}

fn with_fill_profile_sink(enabled: bool, sink: impl FnOnce()) {
    if enabled { sink(); }
}

/// One epoch-fenced collector lock per surface replay, including diagnostics.
/// The resource iterator stays lazy if profiling was disabled or reset.
/// Why a pipeline stage refused its input. Kept apart from timed resources,
/// which retain only the slowest samples; the newest refusals win.
#[derive(Clone, Debug)]
pub struct Rejection {
    pub stage: &'static str,
    pub reason: String,
}

const REJECTION_CAPACITY: usize = 64;

pub(crate) fn record_rejection(stage: &'static str, reason: impl Into<String>) {
    if !is_enabled() { return; }
    let epoch = EPOCH.load(Ordering::Relaxed);
    let mut profile = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if profile.epoch != epoch { return; }
    if profile.rejections.len() == REJECTION_CAPACITY { profile.rejections.pop_front(); }
    profile.rejections.push_back(Rejection { stage, reason: reason.into() });
}

pub(crate) fn record_fill_batch(epoch: u64, batch: &FillProfileBatch,
    resources: impl IntoIterator<Item = ResourceTiming>) {
    with_fill_profile_sink(is_enabled(), || {
        let mut profile = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        add_fill_batch(&mut profile, epoch, batch, resources);
    });
}

pub fn snapshot() -> Snapshot {
    let profile = state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut resources = profile.resources.clone();
    resources.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.duration_ns));
    Snapshot {
        elapsed: profile.started.elapsed(),
        timings: profile.timings,
        resources,
        rejections: profile.rejections.iter().cloned().collect(),
        input_timeline: profile.input_timeline.iter().cloned().collect(),
        input_timeline_dropped: profile.input_timeline_dropped,
    }
}

pub fn summary() -> String {
    let snapshot = snapshot();
    let mut phases: Vec<_> = Phase::ALL
        .iter()
        .copied()
        .filter(|phase| snapshot.timings[*phase as usize].count > 0)
        .collect();
    phases.sort_unstable_by_key(|phase| {
        std::cmp::Reverse(snapshot.timings[*phase as usize].total_ns)
    });
    let mut out = format!("[profile] {:.1}s elapsed", snapshot.elapsed.as_secs_f64());
    let mut shown: Vec<_> = phases.into_iter().take(6).collect();
    if snapshot.timings[Phase::ScrollPaint as usize].count > 0
        && !shown
            .iter()
            .any(|phase| matches!(phase, Phase::ScrollPaint))
    {
        shown.push(Phase::ScrollPaint);
    }
    for phase in shown {
        let timing = snapshot.timings[phase as usize];
        out.push_str(&format!(
            "\n  {}: {:.1}ms total / {} calls / {:.1}ms max",
            phase.name(),
            timing.total_ns as f64 / 1_000_000.0,
            timing.count,
            timing.max_ns as f64 / 1_000_000.0,
        ));
    }
    for resource in snapshot.resources.iter().take(2) {
        out.push_str(&format!(
            "\n  {} {}: {:.1}ms, {} bytes, {}",
            resource.kind,
            resource.source,
            resource.duration_ns as f64 / 1_000_000.0,
            resource.bytes,
            resource.url,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_fill_batch_accumulates_routes_work_and_legacy_timing() {
        let mut profile = ProfileState::new(7);
        let mut batch = FillProfileBatch::default();
        batch.count(FillStat::Replay, 1);
        batch.count(FillStat::TargetPixels, 4096);
        batch.count(FillStat::GeometryPixels, 100);
        batch.count(FillStat::SupportPixels, 12);
        batch.count(FillStat::MaskBytes, 9);
        batch.count(FillStat::DirectPixels, 12);
        batch.count(FillStat::RejectEdges, 1);
        batch.elapsed(FillStat::Aligned, Duration::from_micros(10));
        batch.elapsed(FillStat::Aligned, Duration::from_micros(30));
        batch.raster_fill.add(Duration::from_micros(40));
        for _ in 0..2 { add_fill_batch(&mut profile, 7, &batch, std::iter::empty()); }
        let route = profile.timings[Phase::ReplayFillAligned as usize];
        assert_eq!((route.count, route.total_ns, route.max_ns), (4, 80_000, 30_000));
        let legacy = profile.timings[Phase::RasterFill as usize];
        assert_eq!((legacy.count, legacy.total_ns, legacy.max_ns), (2, 80_000, 40_000));
        assert_eq!(profile.timings[Phase::ReplayFillReplay as usize].count, 2);
        assert_eq!(profile.timings[Phase::ReplayFillTargetPixels as usize].count, 8192);
        for (phase, count) in [(Phase::ReplayFillGeometryPixels, 200),
            (Phase::ReplayFillSupportPixels, 24), (Phase::ReplayFillMaskBytes, 18),
            (Phase::ReplayFillDirectPixels, 24), (Phase::ReplayFillRejectEdges, 2)] {
            let timing = profile.timings[phase as usize];
            assert_eq!((timing.count, timing.total_ns, timing.max_ns), (count, 0, 0));
        }
        assert_eq!(profile.timings[Phase::ReplayFillGenericRect as usize].count, 0);
    }

    #[test]
    fn replay_fill_batch_is_epoch_fenced_and_resources_stay_bounded() {
        let mut profile = ProfileState::new(8);
        let mut batch = FillProfileBatch::default();
        batch.count(FillStat::DirectPixels, 42);
        let stale_resources = std::iter::once_with(|| -> ResourceTiming {
            panic!("stale replay must not format diagnostics")
        });
        add_fill_batch(&mut profile, 7, &batch, stale_resources);
        assert_eq!(profile.timings[Phase::ReplayFillDirectPixels as usize].count, 0);
        assert!(profile.resources.is_empty());
        profile.resources = vec![ResourceTiming { kind: "other", url: "other".into(),
            source: "test", bytes: 0, duration_ns: 1 }; 128];
        add_fill_batch(&mut profile, 8, &batch, [ResourceTiming {
            kind: "replay-fill", url: "command:3".into(), source: "aligned", bytes: 48, duration_ns: 2,
        }]);
        assert_eq!(profile.resources.len(), 128);
        assert_eq!(profile.resources.iter().filter(|resource| resource.kind == "replay-fill").count(), 1);
        assert_eq!(profile.timings[Phase::ReplayFillDirectPixels as usize].count, 42);
    }

    #[test]
    fn replay_fill_disabled_sink_does_not_run_and_phase_names_are_unique() {
        with_fill_profile_sink(false, || panic!("disabled profiling must not lock or consume resources"));
        let names: std::collections::HashSet<_> = FillStat::ALL.into_iter().map(|stat| stat.phase().name()).collect();
        assert_eq!(names.len(), FillStat::ALL.len());
        assert!(names.iter().all(|name| name.starts_with("replay_fill_")));
        for stat in FillStat::ALL {
            assert_eq!(Phase::ALL[stat.phase() as usize], stat.phase());
        }
    }

    #[test]
    fn geometry_font_setup_phase_names_and_all_indices() {
        for (index, phase) in Phase::ALL.iter().enumerate() {
            assert_eq!(*phase as usize, index);
        }
        for (phase, name) in [
            (Phase::GeometryPrepareFontOwnerDbClone, "geometry_prepare_font_owner_db_clone"),
            (Phase::GeometryPrepareFontWorkerConstruct, "geometry_prepare_font_worker_construct"),
            (Phase::GeometryPrepareFontEnvironmentInstall, "geometry_prepare_font_environment_install"),
        ] {
            assert_eq!(phase.name(), name);
            assert_eq!(Phase::ALL.iter().filter(|entry| **entry as usize == phase as usize).count(), 1);
        }
    }

    #[test]
    fn geometry_font_setup_epoch_recording_survives_resource_cap_and_drops_stale_epoch() {
        let mut profile = ProfileState::new(7);
        profile.resources = vec![ResourceTiming { kind: "layout-box", url: "ancestor".into(),
            source: "inclusive", bytes: 0, duration_ns: 1_000_000_000 }; 128];
        for phase in [Phase::GeometryPrepareFontOwnerDbClone, Phase::GeometryPrepareFontWorkerConstruct,
            Phase::GeometryPrepareFontEnvironmentInstall] {
            for millis in [3, 5] {
                record_for_when(true, 7, phase, Duration::from_millis(millis),
                    |phase, duration, epoch| add_timing_for_epoch(&mut profile, phase, duration, epoch));
            }
            let timing = profile.timings[phase as usize];
            assert_eq!((timing.count, timing.total_ns, timing.max_ns), (2, 8_000_000, 5_000_000));
        }
        assert_eq!(profile.resources.len(), 128);
        assert!(profile.resources.iter().all(|entry| entry.duration_ns == 1_000_000_000));
        profile = ProfileState::new(8);
        // Both Span::drop and record_for use this same epoch-fenced accumulator.
        for phase in [Phase::GeometryPrepareFontOwnerDbClone, Phase::GeometryPrepareFontWorkerConstruct,
            Phase::GeometryPrepareFontEnvironmentInstall] {
            record_for_when(true, 7, phase, Duration::from_millis(9),
                |phase, duration, epoch| add_timing_for_epoch(&mut profile, phase, duration, epoch));
            assert_eq!(profile.timings[phase as usize].count, 0);
            assert_eq!(profile.timings[phase as usize].total_ns, 0);
        }
    }

    #[test]
    fn geometry_font_setup_disabled_recording_skips_sink() {
        record_for_when(false, 7, Phase::GeometryPrepareFontWorkerConstruct,
            Duration::ZERO, |_, _, _| panic!("disabled profiling must not lock or allocate collector storage"));
    }

    #[test]
    fn wake_profile_disabled_preserves_arc_identity_and_delivery() {
        let calls = std::sync::Arc::new(AtomicU64::new(0));
        let observed = calls.clone();
        let original: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
            observed.fetch_add(1, Ordering::Relaxed);
        });
        let wrapped = source_wake_when(Some(original.clone()), Phase::WakeHtmlPublish,
            false, |_| panic!("disabled callback must not record")).unwrap();
        assert!(std::sync::Arc::ptr_eq(&original, &wrapped));
        wrapped();
        wrapped();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert!(source_wake_when(None, Phase::WakeHtmlPublish, true,
            |_| panic!("absent callback must not record")).is_none());
    }

    #[test]
    fn wake_profile_enabled_preserves_delivery_lifecycle_and_exact_counts() {
        let profile = std::sync::Arc::new(Mutex::new(ProfileState::new(0)));
        let calls = std::sync::Arc::new(AtomicU64::new(0));
        let observed = calls.clone();
        let original: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(move || {
            observed.fetch_add(1, Ordering::Relaxed);
        });
        let weak = std::sync::Arc::downgrade(&original);
        let recorded = profile.clone();
        let wrapped = source_wake_when(Some(original.clone()), Phase::WakeGeometryVisible,
            true, move |phase| recorded.lock().unwrap().timings[phase as usize].add_count(1)).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&original, &wrapped));
        drop(original);
        assert!(weak.upgrade().is_some());
        for _ in 0..3 { wrapped(); }
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        let profile = profile.lock().unwrap();
        for phase in Phase::ALL {
            assert_eq!(profile.timings[phase as usize].count,
                if phase as usize == Phase::WakeGeometryVisible as usize { 3 } else { 0 });
            assert_eq!(profile.timings[phase as usize].total_ns, 0);
        }
        drop(wrapped);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn fixed_profile_counts_do_not_fabricate_time_or_skipped_outcomes() {
        let mut profile = ProfileState::new(0);
        profile.timings[Phase::FixedReplay as usize].add(Duration::from_millis(10));
        profile.timings[Phase::FixedBuild as usize].add(Duration::from_millis(3));
        profile.timings[Phase::FixedFullRebuiltPixels as usize].add_count(1024 * 320);
        profile.timings[Phase::FixedCacheHit as usize].add_count(1);
        profile.timings[Phase::FixedComposite as usize].add(Duration::from_millis(2));
        profile.timings[Phase::FixedCompositePixels as usize].add_count(1024 * 128);
        assert_eq!(profile.timings[Phase::FixedReplay as usize].count, 1);
        assert_eq!(profile.timings[Phase::FixedReplay as usize].total_ns, 10_000_000);
        assert_eq!(profile.timings[Phase::FixedFullRebuiltPixels as usize].count, 327680);
        assert_eq!(profile.timings[Phase::FixedCompositePixels as usize].count, 131072);
        for phase in [Phase::FixedCacheHit, Phase::FixedFullRebuiltPixels, Phase::FixedCompositePixels] {
            assert_eq!(profile.timings[phase as usize].total_ns, 0);
            assert_eq!(profile.timings[phase as usize].max_ns, 0);
        }
        for phase in [Phase::FixedRegionRefresh, Phase::FixedRegionRebuiltPixels, Phase::FixedDirect] {
            assert_eq!(profile.timings[phase as usize].count, 0, "skipped outcome {}", phase.name());
        }
        let mut count = Timing { count: u64::MAX - 1, total_ns: 17, max_ns: 11 };
        count.add_count(0);
        assert_eq!(count.count, u64::MAX - 1);
        count.add_count(8);
        assert_eq!(count.count, u64::MAX);
        assert_eq!((count.total_ns, count.max_ns), (17, 11));
    }

    #[test]
    fn fixed_and_frame_attribution_phases_have_stable_names_and_indices() {
        for (index, phase) in Phase::ALL.iter().enumerate() {
            assert_eq!(*phase as usize, index);
        }
        for (phase, name) in [
            (Phase::FixedBuild, "fixed_build"),
            (Phase::FixedRegionRefresh, "fixed_region_refresh"),
            (Phase::FixedComposite, "fixed_composite"),
            (Phase::FixedDirect, "fixed_direct"),
            (Phase::FixedCacheHit, "fixed_cache_hit"),
            (Phase::FixedFullRebuiltPixels, "fixed_full_rebuilt_pixels"),
            (Phase::FixedRegionRebuiltPixels, "fixed_region_rebuilt_pixels"),
            (Phase::FixedCompositePixels, "fixed_composite_pixels"),
            (Phase::RootFrameUpdate, "root_frame_update"),
            (Phase::ChildFrameUpdate, "child_frame_update"),
            (Phase::BrowserResizeCommit, "browser_resize_commit"),
        ] {
            assert_eq!(phase.name(), name);
        }
    }

    #[test]
    fn input_timeline_is_bounded_and_keeps_source_geometry_and_queue_delay() {
        let mut profile = ProfileState::new(0);
        for sequence in 0..INPUT_TIMELINE_CAPACITY as u64 + 3 {
            profile.push_input_timeline(InputTimelineEvent {
                sequence,
                at_ms: sequence as f64,
                kind: "debug_dispatch",
                source: "synthetic_hover",
                position: Some((12.0, 34.0)),
                redraw: Some(false),
                physical_size: (3840, 2410),
                dpr: 2.0,
                queue_ms: Some(1250.0),
            });
        }
        assert_eq!(profile.input_timeline.len(), INPUT_TIMELINE_CAPACITY);
        assert_eq!(profile.input_timeline_dropped, 3);
        let first = profile.input_timeline.front().unwrap();
        assert_eq!(first.sequence, 3);
        assert_eq!(first.source, "synthetic_hover");
        assert_eq!(first.physical_size, (3840, 2410));
        assert_eq!(first.dpr, 2.0);
        assert_eq!(first.queue_ms, Some(1250.0));
        assert_eq!(first.redraw, Some(false));
        assert_eq!(ProfileState::new(1).input_timeline_sequence, 0);
        assert!(ProfileState::new(1).input_timeline.is_empty());
    }

    #[test]
    fn timing_tracks_total_and_slowest_sample() {
        let mut timing = Timing::default();
        timing.add(Duration::from_millis(3));
        timing.add(Duration::from_millis(7));
        assert_eq!(timing.count, 2);
        assert_eq!(timing.total_ns, 10_000_000);
        assert_eq!(timing.max_ns, 7_000_000);
    }

    #[test]
    fn phase_names_are_unique() {
        let names: std::collections::HashSet<_> =
            Phase::ALL.iter().map(|phase| phase.name()).collect();
        assert_eq!(names.len(), Phase::ALL.len());
    }

    #[test]
    fn phase_registry_matches_timing_indices() {
        for (index, phase) in Phase::ALL.iter().enumerate() {
            assert_eq!(*phase as usize, index, "{}", phase.name());
        }
    }

    #[test]
    fn css_handoff_finalization_phases_have_distinct_names_and_storage() {
        let mut profile = ProfileState::new(1);
        for (index, (phase, name)) in [
            (Phase::CssHandoffAggregate, "css_handoff_aggregate"),
            (Phase::CssHandoffVariables, "css_handoff_variables"),
            (Phase::CssHandoffShadow, "css_handoff_shadow"),
        ].into_iter().enumerate() {
            assert_eq!(phase.name(), name);
            assert_eq!(Phase::ALL[phase as usize], phase);
            profile.timings[phase as usize].add(Duration::from_micros(index as u64 + 1));
        }
        assert_eq!(profile.timings[Phase::CssHandoffAggregate as usize].total_ns, 1000);
        assert_eq!(profile.timings[Phase::CssHandoffVariables as usize].total_ns, 2000);
        assert_eq!(profile.timings[Phase::CssHandoffShadow as usize].total_ns, 3000);
        assert_eq!(profile.timings[Phase::CssHandoffMerge as usize].count, 0);
    }

    #[test]
    fn css_finalization_detail_phases_have_exact_names_storage_and_epoch_fences() {
        let mut profile = ProfileState::new(8);
        for (index, (phase, name)) in [
            (Phase::CssFinalizeDefinitions, "css_finalize_definitions"),
            (Phase::CssIndexAuthenticate, "css_index_authenticate"),
            (Phase::CssIndexRebuild, "css_index_rebuild"),
            (Phase::CssRootVariableMatch, "css_root_variable_match"),
            (Phase::CssRootVariableCapture, "css_root_variable_capture"),
            (Phase::CssRootVariableResolve, "css_root_variable_resolve"),
        ].into_iter().enumerate() {
            assert_eq!(phase.name(), name);
            assert_eq!(Phase::ALL[phase as usize], phase);
            let elapsed = Duration::from_micros(index as u64 + 1);
            add_timing_for_epoch(&mut profile, phase, elapsed, 7);
            assert_eq!(profile.timings[phase as usize].count, 0);
            add_timing_for_epoch(&mut profile, phase, elapsed, 8);
            assert_eq!(profile.timings[phase as usize].count, 1);
            assert_eq!(profile.timings[phase as usize].total_ns, (index as u64 + 1) * 1000);
        }
        assert_eq!(profile.timings[Phase::CssHandoffVariables as usize].count, 0);
        assert_eq!(profile.timings[Phase::CssHandoffIndex as usize].count, 0);
    }

    #[test]
    fn layout_decision_samples_count_without_adding_duration() {
        let mut timing = Timing::default();
        timing.add(Duration::ZERO);
        timing.add(Duration::ZERO);
        assert_eq!(timing.count, 2);
        assert_eq!(timing.total_ns, 0);
        assert_eq!(timing.max_ns, 0);
    }
}

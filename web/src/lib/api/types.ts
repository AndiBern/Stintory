// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

// Data transfer types shared by both backends (Tauri desktop and sy-server).
// They mirror the Rust types in `sy-model` (crates/sy-model/src/api.rs).
// Keep both sides in sync until we generate these from Rust.

export type BackendKind = 'desktop' | 'server';

export type GameId = 'iracing' | 'f1_25' | 'lmu';

export type SessionType = 'practice' | 'qualifying' | 'race' | 'time_trial' | 'other';

export interface AppInfo {
	name: string;
	/** Release version, e.g. 2026.12.1 */
	version: string;
	/** The app and the server only sync when both have the same one */
	syncVersion: number;
	backend: BackendKind;
}

export interface SessionSummary {
	id: string;
	game: GameId;
	trackKey: string;
	trackName: string;
	carKey: string;
	carName: string;
	sessionType: SessionType;
	/** RFC 3339 timestamp */
	startedAt: string;
	lapCount: number;
	bestLapMs: number | null;
	origin: Origin;
	/** Others can see the session (server only) */
	shared?: boolean;
}

/** Where a session came from. */
export type Origin =
	| { kind: 'own' }
	| { kind: 'imported'; driverName: string | null }
	| { kind: 'synced'; server: string; owner: string };

export interface LapSummary {
	id: string;
	number: number;
	lapTimeMs: number | null;
	sectorTimesMs: number[];
	valid: boolean;
	invalidReason: string | null;
	outLap: boolean;
	inLap: boolean;
	incomplete: boolean;
	flashback: boolean;
	/** Weather, fuel and tyres from the lap's telemetry (absent if unreadable) */
	conditions?: LapConditions | null;
}

/** Per wheel: front left, front right, rear left, rear right. */
export interface Wheels<T = number> {
	fl: T;
	fr: T;
	rl: T;
	rr: T;
}

/** Weather, fuel and tyres of one lap; null where the game doesn't say. */
export interface LapConditions {
	/** °C, average over the lap */
	airTempC: number | null;
	trackTempC: number | null;
	/** 0–1 */
	humidity: number | null;
	weather: string | null;
	fuelStart: number | null;
	fuelUsed: number | null;
	/** `l` or `kg` */
	fuelUnit: string | null;
	/** Surface temperature, °C, average over the lap */
	tyreTempC: Wheels | null;
	/** 0 = new … 1 = worn out, at the end of the lap (before a puncture) */
	tyreWear: Wheels | null;
	/** Tyres that went flat during the lap */
	tyreFlat?: Wheels<boolean> | null;
	tyreCompound?: TyreCompound | null;
}

/** The tyres a lap was driven on. */
export interface TyreCompound {
	/** Per tire at the end of the lap, as the game names them, e.g. `Medium` (LMU can mix all four) */
	fl: string;
	fr: string;
	rl: string;
	rr: string;
	/** F1: the actual compound, e.g. `C3` */
	detail: string | null;
	/** Age of the set in laps (F1) */
	ageLaps: number | null;
	/** The compounds at the lap start if any tire was changed in the lap */
	before: Wheels<string> | null;
}

export interface ConditionsView {
	airTempC: number | null;
	trackTempC: number | null;
	weather: string | null;
}

export interface SessionDetail {
	summary: SessionSummary;
	endedAt: string | null;
	gameVersion: string | null;
	conditions: ConditionsView;
	laps: LapSummary[];
}

export interface CompareRequest {
	/** First lap is the reference for the delta */
	lapIds: string[];
	stepM?: number;
}

export interface LapTrace {
	lapId: string;
	sessionId: string;
	number: number;
	lapTimeMs: number | null;
	valid: boolean;
	/** channel name → values on the distance grid (null = no data) */
	channels: Record<string, (number | null)[]>;
	/** seconds vs. the reference lap, positive = slower */
	deltaS: (number | null)[];
	/**
	 * Who drove the lap, if not the user: the owner of a lap someone shared,
	 * the driver named in an imported file
	 */
	driver?: string | null;
	/** The owner of a lap someone shared (server only) */
	owner?: UserRef | null;
	/** Track key of the lap's session; empty from older backends */
	trackKey?: string;
	/** The car setup the lap was driven with, if known and visible to the user */
	setup?: LapSetup | null;
	/** The lap has a setup, but its owner doesn't share it with the user (server only) */
	setupHidden?: boolean;
	/** The lap's session prescribed the setup (as far as the game says) */
	fixedSetup?: boolean;
}

/**
 * The area the user drove on a track, from their own valid laps, in the
 * game's coordinates (pos_x, pos_y).
 */
export interface DrivenArea {
	/** number of laps it's made of */
	laps: number;
	left: [number, number][];
	right: [number, number][];
}

/** A lap's car setup as a list of settings, in the game's order. */
export interface LapSetup {
	/**
	 * `lap`: recorded with the lap. `session`: the lap is older than setups
	 * per lap, so this is the last setup of its session (it may have changed
	 * after the lap).
	 */
	source: 'lap' | 'session';
	items: SetupItem[];
}

/** One setting of a car setup. */
export interface SetupItem {
	/** e.g. `Tires` or `Chassis · Left front` */
	group: string;
	/** e.g. `Camber` */
	name: string;
	/** As the game shows it, e.g. `-3.5 deg` */
	value: string;
}

/** Which laps a reference list contains. */
export type ReferenceScope = 'all' | 'mine' | 'shared';

/**
 * A lap to compare with: one of the user's own (recorded or imported) or one
 * someone shared, for a track and car. Lists are sorted fastest first.
 */
export interface ReferenceLap {
	lapId: string;
	sessionId: string;
	number: number;
	lapTimeMs: number;
	sectorTimesMs: number[];
	game: GameId;
	trackKey: string;
	trackName: string;
	carKey: string;
	carName: string;
	sessionType: SessionType;
	sessionStartedAt: string;
	origin: Origin;
	/** The owner, for laps someone shared on the server; null for own laps */
	owner: UserRef | null;
	/** Desktop app: only on the server so far ({@link ApiClient.prepareLaps} keeps a copy) */
	remote: boolean;
}

export interface CompareData {
	stepM: number;
	distM: number[];
	units: Record<string, string>;
	laps: LapTrace[];
	/**
	 * Turns of the reference lap and how each lap drives them; null if the
	 * reference has no lateral acceleration
	 */
	turns?: TurnReport | null;
}

export type TurnDirection = 'left' | 'right';

/**
 * A turn, found on the reference lap; distances in metres from the line.
 * Its segment runs from before the earliest braking, lift or turn-in of the
 * compared laps to the next turn's segment and includes the straight after
 * it. The last one wraps around the line (segmentEndM < segmentStartM), so
 * the segment times add up to the lap time.
 */
export interface Turn {
	/** From 1 in driving order from the start/finish line */
	number: number;
	direction: TurnDirection;
	startM: number;
	/** Where the reference is slowest */
	apexM: number;
	endM: number;
	segmentStartM: number;
	segmentEndM: number;
	minRadiusM: number;
	/** Id in Stintory's track data (not for a turn found on the reference lap) */
	id?: string | null;
	/** Official name, if the track data has one */
	name?: string | null;
}

/**
 * Where the turns come from: the track's official turns from Stintory's
 * track data, or found on the reference lap.
 */
export type TurnSource = 'track' | 'detected';

/**
 * How one lap drives one turn. Distances in metres from the line, speeds
 * m/s, pedals 0–1; null where there is no data or the event doesn't happen.
 */
export interface TurnLapStats {
	timeS: number | null;
	/** vs. the reference, positive = slower */
	timeLostS: number | null;
	/** Part of timeLostS up to the apex */
	entryLostS: number | null;
	/** Part of timeLostS after the apex */
	exitLostS: number | null;
	topSpeedMps: number | null;
	liftM: number | null;
	brakeM: number | null;
	brakeMax: number | null;
	brakeReleaseM: number | null;
	minSpeedMps: number | null;
	minSpeedM: number | null;
	minSpeedGear: number | null;
	throttleM: number | null;
	fullThrottleM: number | null;
	exitSpeedMps: number | null;
	flatOut: boolean;
}

export interface TurnReport {
	turns: Turn[];
	/** Missing from older backends: detected */
	source?: TurnSource;
	/** Reference first, like {@link CompareData.laps} */
	laps: { lapId: string; turns: TurnLapStats[] }[];
}

export interface ImportResult {
	files: number;
	sessions: number;
	laps: number;
	/** Laps of .stintory files that were already stored */
	skippedLaps: number;
}

/** What to export: whole sessions and/or single laps. */
export interface ExportSelection {
	sessionIds?: string[];
	lapIds?: string[];
}

export interface ExportRequest extends ExportSelection {
	/** Shown to whoever imports the file; null = anonymous */
	driverName: string | null;
	includeSetup: boolean;
}

export interface ExportResult {
	/** Written file, or directory for several CSV files */
	path: string;
	sessions: number;
	laps: number;
}

export interface ImportProgress {
	fraction: number;
	laps: number;
}

/** How an AI assistant on this computer starts the app's MCP server. */
export interface McpCommand {
	command: string;
	args: string[];
	env: Record<string, string>;
}

export interface Settings {
	dataDir: string;
	/** Desktop app: how to start its MCP server for AI assistants */
	mcpCommand?: McpCommand | null;
	/** Desktop app: closing the window hides the app in the system tray */
	closeToTray: boolean;
	keepRawRecordings: boolean;
	rawStorageBytes: number;
	failedRecordings: number;
	/** Driver name of the last export */
	exportDriverName: string | null;
	/** Recording F1 25 (UDP telemetry) */
	f1Capture: F1CaptureSettings;
	/** Where the app listens for F1 packets right now, e.g. `127.0.0.1:20777` */
	f1Listening: string | null;
	/** Why the app can't listen for F1 packets */
	f1Error: string | null;
	/** Recording Le Mans Ultimate (shared memory) */
	lmuCapture: LmuCaptureSettings;
	/** Le Mans Ultimate can be recorded on this platform (Windows; Linux through the Proton bridge or /dev/shm) */
	lmuAvailable: boolean;
	/** What the app sees of Le Mans Ultimate right now */
	lmuStatus: string | null;
	/** Something to do in the game first (e.g. turn on Enable Plugins) */
	lmuHint: string | null;
	/** Games in Proton can be recorded through the Proton bridge (Linux) */
	bridgeAvailable: boolean;
	/** The Proton bridge */
	protonBridge: ProtonBridgeSettings;
	/** What the app sees of the bridge right now */
	bridgeStatus: string | null;
	/** Why the bridge can't be used (e.g. sy-bridge.exe is missing) */
	bridgeError: string | null;
	/** Where sy-bridge.exe is */
	bridgeExe: string | null;
	/** The Steam launch option that starts the bridge with a game */
	bridgeLaunchOption: string | null;
}

/** Settings of the Proton bridge (Linux). */
export interface ProtonBridgeSettings {
	enabled: boolean;
	/** TCP port on 127.0.0.1; default 20790 */
	port: number;
}

/** Settings for recording Le Mans Ultimate. */
export interface LmuCaptureSettings {
	enabled: boolean;
	/** Linux: where the game's shared memory comes from */
	source: LmuSource;
}

/**
 * Where the Linux app reads Le Mans Ultimate from: Stintory's Proton bridge,
 * or `/dev/shm/LMU_Data` put there by another shared-memory bridge.
 */
export type LmuSource = 'protonBridge' | 'sharedMemory';

/** Settings for recording F1 25 (UDP telemetry). */
export interface F1CaptureSettings {
	enabled: boolean;
	/** UDP port; the game's default is 20777 */
	port: number;
	/** Also accept packets from consoles and other PCs */
	allowRemote: boolean;
	/** Forward every packet to these `host:port` addresses (other apps) */
	forward: string[];
}

export type RecorderState = 'unsupported' | 'waiting' | 'recording';

export interface RecorderStatus {
	state: RecorderState;
	game: GameId | null;
	trackName: string | null;
	carName: string | null;
	laps: number;
	lastLapMs: number | null;
	/** Something to do before a running game can be recorded */
	hint?: string | null;
}

// ----- server accounts (HttpApi only) -----

/** The logged-in user. */
export interface Me {
	id: string;
	username: string;
	displayName: string;
	isAdmin: boolean;
	totpEnabled: boolean;
	hasPasskey: boolean;
	/** Must set a new password before anything else */
	mustChangePassword: boolean;
	/** Must set up a second factor first (enforced by the admin) */
	twoFactorRequired: boolean;
}

export interface AuthStatus {
	user: Me | null;
	csrfToken: string | null;
	registrationOpen: boolean;
}

export type LoginResponse =
	| { status: 'ok'; user: Me; csrfToken: string }
	| { status: 'secondFactor'; challenge: string; methods: string[] };

export interface TotpSetup {
	/** Base32, for manual entry */
	secret: string;
	uri: string;
	qrSvg: string;
}

export interface RecoveryCodes {
	recoveryCodes: string[];
}

/** A browser session of the user (account page). */
export interface BrowserSession {
	id: string;
	current: boolean;
	userAgent: string | null;
	ip: string | null;
	createdAt: string;
	lastSeenAt: string;
}

export interface AdminUser {
	id: string;
	username: string;
	displayName: string;
	isAdmin: boolean;
	disabled: boolean;
	totpEnabled: boolean;
	hasPasskey: boolean;
	mustChangePassword: boolean;
	createdAt: string;
}

/** A passkey of the logged-in user. */
export interface PasskeyInfo {
	id: string;
	name: string;
	createdAt: string;
	lastUsedAt: string | null;
}

export interface UserUpdate {
	disabled?: boolean;
	isAdmin?: boolean;
	resetPassword?: boolean;
	resetTwoFactor?: boolean;
}

export interface TemporaryPassword {
	id: string | null;
	temporaryPassword: string | null;
}

export interface ServerSettings {
	registration: 'closed' | 'open';
	enforce2fa: boolean;
	allowShareEveryone: boolean;
}

export interface AuditEntry {
	at: string;
	username: string | null;
	event: string;
	ip: string | null;
	details: Record<string, unknown>;
}

// ----- sync with a server (desktop) -----

export type SyncState = 'disconnected' | 'connecting' | 'idle' | 'syncing';

/** Which side to update before the app and the server sync again. */
export type UpdateNeeded = 'app' | 'server';

export interface SyncStatus {
	state: SyncState;
	serverUrl: string | null;
	username: string | null;
	deviceName: string | null;
	autoSync: boolean;
	/** false: the token is kept in the app's data folder (no keychain) */
	tokenInKeychain: boolean;
	lastSyncAt: string | null;
	lastPushed: number;
	lastPulled: number;
	lastError: string | null;
	/** Release version; known once the app talked to the server */
	serverVersion: string | null;
	/** Set when the app and the server have different sync versions (no sync then) */
	updateNeeded: UpdateNeeded | null;
}

/** A desktop app connected to the user's account (server). */
/** An OAuth authorization request as the consent page shows it. */
export interface OAuthAuthorizeInfo {
	/** The client's own name (unverified) */
	clientName: string;
	clientId: string;
	/** Host of the client's metadata document (verified), if it has one */
	clientHost: string | null;
	/** Where the browser goes back to */
	redirectHost: string;
	/** The redirect goes to a program on this computer */
	localRedirect: boolean;
	/** Set when the request is invalid in a way the client is told about */
	redirectTo: string | null;
}

/** What a device token may do: the desktop app (sync) or an AI assistant (read, MCP only). */
export type TokenScope = 'sync' | 'read';

export interface DeviceInfo {
	id: string;
	/** missing from older servers: sync */
	scope?: TokenScope;
	name: string;
	createdAt: string;
	lastUsedAt: string | null;
	lastIp: string | null;
}

export interface NewDevice {
	token: string;
	device: DeviceInfo;
	user: Me;
}

// ----- teams and sharing (on the server) -----

/** Another user, as far as others may see them. */
export interface UserRef {
	id: string;
	username: string;
	displayName: string;
}

export type TeamRole = 'owner' | 'admin' | 'member';

export interface TeamSummary {
	id: string;
	name: string;
	/** The user's own role */
	role: TeamRole;
	memberCount: number;
	createdAt: string;
}

export interface TeamMember {
	user: UserRef;
	role: TeamRole;
	joinedAt: string;
}

export interface TeamInvite {
	id: string;
	kind: 'user' | 'link';
	invitee: UserRef | null;
	invitedBy: UserRef | null;
	expiresAt: string | null;
	/** null = unlimited */
	maxUses: number | null;
	uses: number;
	createdAt: string;
	/** The link; only in the answer that creates it */
	url?: string;
}

export interface TeamDetail extends TeamSummary {
	members: TeamMember[];
	/** Open invitations (owners and admins only) */
	invites: TeamInvite[];
}

export interface TeamRef {
	id: string;
	name: string;
}

/** An invitation waiting for the user's answer. */
export interface MyInvite {
	id: string;
	team: TeamRef;
	invitedBy: UserRef | null;
	createdAt: string;
}

export interface InviteLinkPreview {
	team: TeamRef;
	invitedBy: UserRef | null;
	alreadyMember: boolean;
}

/**
 * Who something is shared with. Users and teams can also see the car setups
 * (`withSetup`); everyone on the server never.
 */
export type Grantee =
	| { kind: 'user'; id: string; username: string; displayName: string; withSetup?: boolean }
	| { kind: 'team'; id: string; name: string; withSetup?: boolean }
	| { kind: 'everyone' };

export type SharingMode = 'inherit' | 'custom';

/** Where the effective audience comes from. */
export type SharingSource = 'own' | 'session' | 'default' | 'imported';

export interface SharingState {
	mode: SharingMode;
	/** Own grants (empty with `inherit`) */
	grants: Grantee[];
	source: SharingSource;
	/** Who can see it right now */
	effective: Grantee[];
	/** The admin allows sharing with everyone */
	everyoneAllowed: boolean;
}

export interface SharingUpdate {
	mode: SharingMode;
	grants: Grantee[];
}

export interface DefaultSharing {
	grants: Grantee[];
	everyoneAllowed: boolean;
	/** Sessions that use the default */
	inheritingSessions: number;
}

/** A session someone shared with the user. */
export interface SharedSession extends SessionSummary {
	owner: UserRef;
}

/** A track and car with laps others shared with the user. */
export interface SharedTrack {
	game: GameId;
	trackKey: string;
	trackName: string;
	carKey: string;
	carName: string;
	/** Shared laps that count for a best lap */
	laps: number;
	/** People who shared them */
	drivers: number;
	bestLapMs: number | null;
	bestDriver: UserRef | null;
	/** The user's own fastest lap here */
	ownBestLapMs: number | null;
	/** Start of the newest session with a shared lap */
	latestAt: string;
}

// Package session is one user's LINE account for Pigeon: signing it in as a LINE Chrome
// extension (a sub device of the phone), its encryption keys, the messages it receives and the
// ones it sends. LINE itself is reached through github.com/beeper/line's client (pkg/line, and
// pkg/e2ee for Letter Sealing, LINE's end-to-end encryption), without its Matrix bridge: what
// this package does is what that bridge's connector does around the client (login_qr.go,
// e2ee_keys.go, handle_message.go, send_message.go, sync.go), cut down to what Pigeon needs.
//
// LINE keeps one Chrome-extension session per account: signing in here signs out the LINE Chrome
// extension wherever it was, and the other way round.
package session

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/beeper/line/pkg/e2ee"
	"github.com/beeper/line/pkg/line"
)

// Saved is what a session needs to start again without a new login. It holds the account's
// tokens and its encryption keys: it is kept only on the bridge's volume, never logged.
type Saved struct {
	Mid  string `json:"mid"`  // the account's LINE id ("u…")
	Name string `json:"name"` // its display name, when it signed in

	AccessToken  string `json:"access_token"`
	RefreshToken string `json:"refresh_token,omitempty"`
	// LINE's certificate for this device: a later QR login with it needs no PIN on the phone
	Certificate string `json:"certificate,omitempty"`

	// Letter Sealing. NoE2EE: the account has it off. ExportedKeyMap: the account's own private
	// keys, as the keychain gave them at login; without them nothing encrypted can be read.
	NoE2EE            bool              `json:"no_e2ee,omitempty"`
	EncryptedKeyChain string            `json:"encrypted_key_chain,omitempty"`
	E2EEPublicKey     string            `json:"e2ee_public_key,omitempty"`
	E2EEVersion       string            `json:"e2ee_version,omitempty"`
	E2EEKeyID         string            `json:"e2ee_key_id,omitempty"`
	ExportedKeyMap    map[string]string `json:"exported_key_map,omitempty"`

	// the last operation received: listening again starts after it, so nothing is missed
	OpRevision int64 `json:"op_revision,omitempty"`
}

// ErrNoKeychain: LINE gave no keys at login although the account has Letter Sealing on. The
// bridge's README: QR login needs a Letter Sealing keychain on the phone.
var ErrNoKeychain = errors.New("LINE gave no encryption keys at login: open LINE on the phone once, then try again")

// ErrSignedOutAtOnce: LINE signed the new session out as soon as it was made (it happens with
// QR logins on some accounts); the bridge falls back to email and password then.
var ErrSignedOutAtOnce = errors.New("LINE signed the new session out at once: try again, or sign in with email and password")

// QRLogin is one sign-in by QR code: shown here, scanned with LINE on the phone, then (for a
// device LINE doesn't know yet) a PIN shown here and typed on the phone.
type QRLogin struct {
	client      *line.Client
	authSession string
	qr          *line.QRCodeResponse
	certificate string
	ctx         context.Context
	cancel      context.CancelFunc
}

// StartQR begins a sign-in and gives the link to show as a QR code. certificate is the one a
// previous login of this account gave (Saved.Certificate), or "": with it the PIN is skipped.
// The sign-in gives up after 10 minutes.
func StartQR(ctx context.Context, certificate string) (*QRLogin, string, error) {
	attemptCtx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 10*time.Minute)
	client := line.NewClient("")
	authSession, qr, err := client.StartQRLogin(attemptCtx)
	if err != nil {
		cancel()
		return nil, "", fmt.Errorf("start QR login: %w", err)
	}
	q := &QRLogin{client: client, authSession: authSession, qr: qr, certificate: certificate, ctx: attemptCtx, cancel: cancel}
	return q, qr.CallbackURL, nil
}

// poll asks LINE again while a long poll merely expired, up to what LINE allows, as the bridge does.
func (q *QRLogin) poll(ctx context.Context, check func(context.Context, string) error, retryExpired bool) error {
	ctx, stop := mergeDone(ctx, q.ctx)
	defer stop()
	count := max(1, min(q.qr.LongPollingMaxCount, 10))
	for attempt := 0; ; attempt++ {
		err := check(ctx, q.authSession)
		if err == nil || ctx.Err() != nil || attempt+1 >= count || !retryExpired || !line.IsQRLoginPollExpired(err) {
			if err == nil && ctx.Err() != nil {
				err = ctx.Err()
			}
			return err
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(min(time.Second<<attempt, 30*time.Second)):
		}
	}
}

// WaitScanned returns once the QR code was scanned and accepted on the phone.
func (q *QRLogin) WaitScanned(ctx context.Context) error {
	timeout := time.Duration(q.qr.LongPollingIntervalSeconds) * time.Second
	if timeout <= 0 {
		timeout = 150 * time.Second
	}
	return q.poll(ctx, func(ctx context.Context, s string) error {
		return q.client.CheckQRCodeVerifiedContext(ctx, s, timeout)
	}, true)
}

// PIN gives the code to type on the phone, or "" when LINE already trusts this device (its
// certificate) and no PIN is needed. The certificate is checked even when there is none: LINE
// gives no PIN to a sign-in that skipped that step (it answers that the QR code has expired).
func (q *QRLogin) PIN(ctx context.Context) (string, error) {
	verified, err := q.client.VerifyQRCertificate(ctx, q.authSession, q.certificate)
	if err != nil {
		return "", fmt.Errorf("verify certificate: %w", err)
	}
	if verified {
		return "", nil
	}
	pin, err := q.client.CreatePinCode(ctx, q.authSession)
	if err != nil {
		return "", fmt.Errorf("create PIN: %w", err)
	}
	return pin, nil
}

// WaitPIN returns once the PIN was typed on the phone.
func (q *QRLogin) WaitPIN(ctx context.Context) error {
	return q.poll(ctx, q.client.CheckPinCodeVerifiedContext, false)
}

// Finish completes the sign-in: the tokens, the account, and its encryption keys from the keychain
// LINE sends to a new device.
func (q *QRLogin) Finish(ctx context.Context) (*Saved, error) {
	defer q.Close()
	res, err := q.client.QRCodeLoginV2(ctx, q.authSession)
	if err != nil {
		if strings.Contains(err.Error(), "V3_TOKEN_CLIENT_LOGGED_OUT") {
			return nil, ErrSignedOutAtOnce
		}
		return nil, fmt.Errorf("QR login: %w", err)
	}
	return finishLogin(ctx, res)
}

// Close abandons the sign-in (Finish closes it too).
func (q *QRLogin) Close() {
	q.cancel()
	q.client.LoginAttempt.Close()
}

func finishLogin(ctx context.Context, res *line.LoginResult) (*Saved, error) {
	token := res.AuthToken
	refresh := ""
	if res.TokenV3IssueResult != nil {
		if token == "" {
			token = res.TokenV3IssueResult.AccessToken
		}
		refresh = res.TokenV3IssueResult.RefreshToken
	}
	if token == "" {
		return nil, errors.New("LINE gave no access token")
	}
	client := line.NewClient(token)
	client.LoginAttempt = res.Attempt
	profile, err := client.GetProfileContext(ctx)
	if err != nil {
		return nil, fmt.Errorf("read the account: %w", err)
	}
	if profile.Mid == "" || (res.Mid != "" && res.Mid != profile.Mid) {
		return nil, errors.New("the login doesn't match the account it signed in")
	}
	saved := &Saved{
		Mid: profile.Mid, Name: profile.DisplayName,
		AccessToken: token, RefreshToken: refresh, Certificate: res.Certificate,
		NoE2EE:            res.NoE2EE,
		EncryptedKeyChain: res.EncryptedKeyChain, E2EEPublicKey: res.E2EEPublicKey,
		E2EEVersion: res.E2EEVersion, E2EEKeyID: res.E2EEKeyID,
	}
	if res.EncryptedKeyChain != "" && res.E2EEPublicKey != "" {
		exported, err := exportKeys(res, client)
		if err != nil {
			return nil, fmt.Errorf("read the encryption keys: %w", err)
		}
		saved.ExportedKeyMap = exported
	}
	if !saved.NoE2EE && len(saved.ExportedKeyMap) == 0 {
		return nil, ErrNoKeychain
	}
	return saved, nil
}

// exportKeys opens the keychain LINE sent with the login, with the login attempt's own crypto
// runner (the one that holds the key it was sealed to): the connector's exportLoginE2EEKeys.
func exportKeys(res *line.LoginResult, client *line.Client) (map[string]string, error) {
	if res.Attempt == nil {
		return nil, errors.New("no login attempt to open the keychain with")
	}
	mgr := e2ee.NewManagerWithRunner(res.Attempt.Runner)
	ei3, err := client.GetEncryptedIdentityV3()
	if err != nil {
		return nil, fmt.Errorf("EncryptedIdentityV3: %w", err)
	}
	if err := mgr.InitStorage(ei3.WrappedNonce, ei3.KDFParameter1, ei3.KDFParameter2); err != nil {
		return nil, fmt.Errorf("init storage: %w", err)
	}
	exported, err := mgr.InitFromLoginKeyChain(res.E2EEPublicKey, res.EncryptedKeyChain)
	if err != nil {
		return nil, fmt.Errorf("open the login keychain: %w", err)
	}
	return exported, nil
}

// mergeDone is ctx, also done when other is.
func mergeDone(ctx, other context.Context) (context.Context, func()) {
	merged, cancel := context.WithCancel(ctx)
	stop := context.AfterFunc(other, cancel)
	return merged, func() { stop(); cancel() }
}

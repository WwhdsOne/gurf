package configpolicy

import (
	"crypto/tls"
	"net/http"
)

const lower = tls.VersionTLS11
const enable = true

func values(verify Review, flag bool) {
	_ = tls.Config{MinVersion: lower}
	_ = tls.Config{MaxVersion: tls.VersionTLS12, MinVersion: tls.VersionTLS13}
	_ = tls.Config{InsecureSkipVerify: !enable}
	_ = tls.Config{InsecureSkipVerify: enable}
	_ = tls.Config{InsecureSkipVerify: flag, PreferServerCipherSuites: false}
	_ = tls.Config{PreferServerCipherSuites: false, InsecureSkipVerify: flag}
	var config tls.Config
	config.VerifyPeerCertificate = verify
	config.SessionTicketsDisabled = true
	copy := tls.Config{}
	copy.VerifyPeerCertificate = verify
	copy.PreferServerCipherSuites = flag
	other := new(tls.Config)
	other.VerifyPeerCertificate = verify
	other.PreferServerCipherSuites = false
}
func policy(x *http.CrossOriginProtection) {
	x.AddInsecureBypassPattern("")
	x.AddInsecureBypassPattern("/" + "*")
	x.AddInsecureBypassPattern("/example")
	x.AddInsecureBypassPattern("  ")
}

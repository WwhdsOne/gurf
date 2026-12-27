package configpolicy

import (
	t "crypto/tls"
	"crypto/x509"
)

type Review func([][]byte, [][]*x509.Certificate) error

func versions() {
	_ = t.Config{}
	_ = t.Config{MinVersion: t.VersionTLS11}
	_ = &t.Config{MaxVersion: t.VersionTLS12}
	_ = t.Config{MinVersion: t.VersionTLS12, MaxVersion: t.VersionTLS13}
	_ = t.Config{MinVersion: 0}
	_ = t.Config{MinVersion: 0x302}
	const floor = t.VersionTLS10
	_ = t.Config{MinVersion: floor}
	_ = t.Config{MinVersion: t.VersionTLS10} // #nosec G402
}
func flags(input bool) {
	_ = t.Config{InsecureSkipVerify: input}
	_ = t.Config{InsecureSkipVerify: false}
	_ = t.Config{PreferServerCipherSuites: false}
	_ = t.Config{PreferServerCipherSuites: input}
	const useDefault = true
	_ = t.Config{PreferServerCipherSuites: useDefault}
	_ = t.Config{PreferServerCipherSuites: !true}
	_ = t.Config{MinVersion: t.VersionTLS10, PreferServerCipherSuites: false}
	_ = t.Config{CipherSuites: []uint16{t.TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256}}
	_ = t.Config{CipherSuites: []uint16{t.TLS_RSA_WITH_AES_128_CBC_SHA}}
	var c t.Config
	c.PreferServerCipherSuites = false
	c.MinVersion = t.VersionTLS10
}
func review(fn Review, check func(t.ConnectionState) error) {
	_ = t.Config{VerifyPeerCertificate: fn}
	_ = &t.Config{VerifyPeerCertificate: fn, VerifyConnection: check}
	_ = t.Config{VerifyPeerCertificate: fn, SessionTicketsDisabled: true}
	_ = t.Config{VerifyPeerCertificate: nil}
	var c t.Config
	c.VerifyPeerCertificate = fn
	a := &t.Config{}
	a.VerifyPeerCertificate = fn
	a.VerifyConnection = check
}

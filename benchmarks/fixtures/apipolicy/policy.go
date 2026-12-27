// Isolated syntax fixtures. No main function or tests execute these calls.
package policy

import (
	"crypto/des"
	digest "crypto/md5"
	"crypto/rc4"
	"crypto/rsa"
	"crypto/sha1"
	tmpl "html/template"
	"math/rand"
	v2 "math/rand/v2"
	"net"
	"net/http"
	_ "net/http/cgi"
	_ "net/http/pprof"
	"os"
	"path/filepath"
	"unsafe"

	"golang.org/x/crypto/md4"
	"golang.org/x/crypto/ripemd160"
	"golang.org/x/crypto/ssh"
)

func imports() {
	_ = digest.New()
	_ = sha1.Sum(nil)
	_, _ = des.NewCipher(nil)
	_, _ = rc4.NewCipher(nil)
	_ = md4.New()
	_ = ripemd160.New()
	_ = ssh.InsecureIgnoreHostKey()
	_, _ = rsa.GenerateKey(nil, 1024)
	_, _ = rsa.GenerateKey(nil, 2048)
	_ = rand.Intn(3)
	_ = v2.Uint64()
	_ = rand.NewSource(1)
	_ = digest.Sum(nil) // #nosec G401
}

func api(text string) {
	_ = unsafe.StringData(text)
	_ = unsafe.Sizeof(text)
	_ = tmpl.HTML(text)
	_ = tmpl.HTML("fixed")
	_ = http.Dir("/")
	_ = http.Dir(".")
	_ = http.Server{}
	_ = http.Server{ReadHeaderTimeout: 1}
	_ = http.Serve(nil, nil)
	_, _ = net.Listen("tcp", ":0")
	_, _ = net.Listen("tcp", "127.0.0.1:0")
	_, _ = os.Create(filepath.Join(os.TempDir(), "test"))
	_, _ = os.CreateTemp("", "test-*")
}

type local struct{}

func (local) New() int { return 1 }

func shadow(digest local) {
	_ = digest.New()
}

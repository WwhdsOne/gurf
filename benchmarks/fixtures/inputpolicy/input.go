package inputpolicy

import (
	"io/ioutil"
	h "net/http"
	fs "os"
	"path"
	fp "path/filepath"
	"strings"
)

const fixed = "sample"

var shared = "sample"

func Requests(target string, client *h.Client) {
	local := fixed
	_, _ = h.Get(target)
	_, _ = h.Head(target)
	_, _ = h.Post(target, "", nil)
	_, _ = h.PostForm(target, nil)
	_, _ = h.Get(shared)
	_, _ = h.Get(local)
	_, _ = h.Get(fixed)
	_, _ = h.Get("sample")
	_, _ = h.Get("prefix" + target)
	_, _ = client.Get(target)
	_, _ = h.Get((target))
	{
		target := "other"
		_, _ = h.Get(target)
	}
}
func Paths(name string) {
	local := fixed
	_, _ = fs.Open(name)
	_, _ = fs.Create(name)
	_, _ = fs.OpenFile(name, 0, 0)
	_, _ = fs.ReadFile(name)
	_, _ = ioutil.ReadFile(name)
	_, _ = fs.ReadFile(local)
	_, _ = fs.ReadFile(shared)
	_, _ = fs.ReadFile(fixed)
	_, _ = fs.ReadFile("docs/" + name)
	_, _ = fs.ReadFile(fp.Join("docs", name))
	_, _ = fs.ReadFile(path.Join("docs", name+".txt"))
	_, _ = fs.ReadFile(fp.Join("docs", "info"))
	_, _ = fs.ReadFile(fp.Clean(name))
	_, _ = fs.ReadFile(strings.TrimSpace(name))
	_, _ = fs.ReadFile(fp.Join("docs", fp.Clean(name)))
	clean := fp.Clean(name)
	_, _ = fs.ReadFile(clean)
	rel, _ := fp.Rel("docs", name)
	_, _ = fs.Open(rel)
	joined := fp.Join("docs", name)
	_, _ = fs.ReadFile(joined)
	known := fp.Join("docs", "info")
	_, _ = fs.ReadFile(known)
	nested := fp.Join("docs", clean)
	_, _ = fs.ReadFile(nested)
	joined = fp.Clean(joined)
	_, _ = fs.ReadFile(joined)
	{
		name := "other"
		_, _ = fs.Open(name)
	}
}

func Grouped(a, b string) {
	a = fp.Clean(a)
	_, _ = fs.ReadFile(a)
	_, _ = fs.ReadFile(b)
	var name string
	name = fp.Join("docs", a)
	_, _ = fs.Open(name)
	_, _ = fs.Open(fp.Join("docs", b)) // #nosec G304
}

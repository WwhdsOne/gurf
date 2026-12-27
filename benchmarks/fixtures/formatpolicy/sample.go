package formatpolicy

import (
	"bufio"
	"encoding/gob"
	x "encoding/xml"
	"html"
	"io"
	"net/http"
	"net/mail"
	"net/smtp"
	"net/url"
	"strings"
	"text/template"
)

func Preview(output http.ResponseWriter, labels *bufio.Scanner) {
	label := labels.Text()
	output.Write([]byte(label))
	output.Write([]byte(html.EscapeString(label)))
	output.Write([]byte("sample"))
}
func Layout(layout *template.Template, labels *bufio.Scanner) {
	label := labels.Text()
	_, _ = layout.Parse(label)
	_, _ = layout.Parse(html.EscapeString(label))
	_, _ = layout.Parse("sample")
}
func Address(client *smtp.Client, labels *bufio.Scanner) {
	label := labels.Text()
	_ = client.Mail(label)
	_ = client.Rcpt(label)
	parsed, _ := mail.ParseAddress(label)
	_ = client.Mail(parsed.Address)
	_ = client.Rcpt("sample")
}
func Decode(reader *bufio.Reader, labels *bufio.Scanner) {
	var value string
	_ = x.NewDecoder(reader)
	_ = gob.NewDecoder(reader)
	_ = x.NewDecoder(io.LimitReader(reader, 100))
	_ = x.Unmarshal([]byte(labels.Text()), &value)
	_ = x.Unmarshal([]byte(""), &value)
	_ = gob.NewDecoder(strings.NewReader("sample"))
}
func Route(next *url.URL) {
	label := next.Path
	http.Redirect(nil, nil, label, 0)
	http.Redirect(nil, nil, url.PathEscape(label), 0)
	http.Redirect(nil, nil, "/sample", 0)
}

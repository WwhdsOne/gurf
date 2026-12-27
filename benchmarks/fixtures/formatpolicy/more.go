package formatpolicy

import (
	"bufio"
	"encoding/xml"
	t "html/template"
	"io"
	web "net/http"
	"net/smtp"
	"net/url"
	"os"
	"strings"
)

func Labels(v url.Values, w web.ResponseWriter) {
	label := v.Get("label")
	w.Write([]byte(label))
	w.Write([]byte(url.QueryEscape(label)))
	_ = t.HTML(label)
	_ = t.HTMLAttr(label)
	_ = t.JS(label)
	web.Redirect(nil, nil, label, 0)
	web.Redirect(nil, nil, url.QueryEscape(label), 0)
}
func Draft(s *bufio.Scanner) {
	label := s.Text()
	_ = smtp.SendMail("", nil, label, nil, nil)
	_ = smtp.SendMail("", nil, "", []string{label}, nil)
	_ = smtp.SendMail("", nil, "", nil, []byte(label))
}
func Read(flag bool, reader *bufio.Reader, options *bufio.Scanner) {
	var label string
	if flag {
		label = options.Text()
	} else {
		label = "title"
	}
	_ = xml.Unmarshal([]byte(label), new(string))
	label = "title"
	_ = xml.Unmarshal([]byte(label), new(string))
	limited := io.LimitReader(reader, 200)
	_ = xml.NewDecoder(limited)
	_ = xml.NewDecoder(strings.NewReader(os.Getenv("SAMPLE_LABEL")))
}

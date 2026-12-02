"use strict";
(function () {
  var status = document.getElementById("status");
  var who = document.getElementById("who");
  var signin = document.getElementById("signin");
  var signout = document.getElementById("signout");

  function csrf() {
    var match = document.cookie.match(/(?:^|; )traction_review_csrf=([^;]*)/);
    return match ? match[1] : "";
  }

  function signedOut(text) {
    status.textContent = text;
    signin.hidden = false;
    signout.hidden = true;
    who.textContent = "";
  }

  fetch("/v1/review/me", { credentials: "same-origin" })
    .then(function (response) {
      if (response.status === 401) return signedOut("You are not signed in.");
      if (response.status === 403) return signedOut("This account is not a reviewer.");
      return response.json().then(function (me) {
        who.textContent = me.display_name + " (" + me.role + ")";
        status.textContent = "Signed in.";
        signin.hidden = true;
        signout.hidden = false;
      });
    })
    .catch(function () { signedOut("The server could not be reached."); });

  signout.addEventListener("click", function () {
    fetch("/v1/review/logout", {
      method: "POST",
      credentials: "same-origin",
      headers: { "X-CSRF-Token": csrf() },
    }).then(function () { signedOut("Signed out."); });
  });
})();

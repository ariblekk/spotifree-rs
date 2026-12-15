// Only Rust's server-side superuser credential may enter this gateway.
for (const method of ["GET", "POST", "PUT", "PATCH", "DELETE"]) {
  routerAdd(method, "/api/blexsy/{path...}", (e) => {
    return require(`${__hooks}/account.js`).handle(e);
  }, $apis.requireSuperuserAuth(), $apis.bodyLimit(2097152));
}

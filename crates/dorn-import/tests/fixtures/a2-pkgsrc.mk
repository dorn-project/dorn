DISTNAME=	tiny-1.0
MASTER_SITES=	${MASTER_SITE_GITHUB:=example/}
GITHUB_TAG=	v${PKGVERSION_NOREV}
LICENSE=	mit
USE_LANGUAGES=	c c++
.include "../../devel/cmake/build.mk"
.include "../../devel/dep/buildlink3.mk"
.include "../../mk/bsd.pkg.mk"
